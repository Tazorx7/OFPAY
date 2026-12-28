// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.24;

/// @title OfpayTransactionNotary
/// @notice A minimal tamper-resistant record of backend-reconciled OFPAY payments.
/// @dev Validation, balances and disputes are intentionally handled off-chain by
///      the backend. This contract stores only a transaction hash.
contract OfpayTransactionNotary {
    error InvalidBackendSigner();
    error Unauthorized(address caller);
    error AlreadyRegistered(bytes32 txId);
    error InvalidTransactionId();
    error InvalidCheckpoint();
    error CheckpointNotMonotonic(uint64 epoch, uint64 lastAnchoredEpoch);
    error CheckpointAlreadyAnchored(uint64 epoch);

    event TransactionRegistered(bytes32 indexed txId, address indexed submitter, uint256 timestamp);
    event CheckpointAnchored(
        uint64 indexed epoch, bytes32 checkpointHash, address indexed submitter, uint256 timestamp
    );

    /// @notice The backend account permitted to submit reconciled transaction IDs.
    /// @dev Immutable: MVP has no on-chain administrator or key-rotation method.
    address public immutable backendSigner;

    /// @notice Highest checkpoint epoch written so far; `0` means none.
    uint64 public lastAnchoredEpoch;

    mapping(bytes32 txId => bool isRegistered) private registered;
    mapping(uint64 epoch => bytes32 checkpointHash) private checkpoints;

    constructor(address backendSigner_) {
        if (backendSigner_ == address(0)) revert InvalidBackendSigner();
        backendSigner = backendSigner_;
    }

    /// @notice Records a reconciled OFPAY transaction exactly once.
    /// @param txId The 32-byte SHA-256 transaction ID computed by the payment engine.
    function registerTransaction(bytes32 txId) external {
        if (msg.sender != backendSigner) revert Unauthorized(msg.sender);
        if (txId == bytes32(0)) revert InvalidTransactionId();
        if (registered[txId]) revert AlreadyRegistered(txId);

        registered[txId] = true;
        emit TransactionRegistered(txId, msg.sender, block.timestamp);
    }

    /// @notice Returns whether the transaction ID has been recorded.
    function isRegistered(bytes32 txId) external view returns (bool) {
        return registered[txId];
    }

    /// @notice Anchors a hash of the backend's reconciled transaction set.
    /// @dev Epochs are strictly increasing and each one is written once, so the
    ///      backend cannot silently replace an existing checkpoint. The caller
    ///      is the same immutable backend signer as `registerTransaction`.
    /// @param epoch Monotonic checkpoint number (first anchor is `1`).
    /// @param checkpointHash SHA-256 of the engine's canonical checkpoint.
    function anchorCheckpoint(uint64 epoch, bytes32 checkpointHash) external {
        if (msg.sender != backendSigner) revert Unauthorized(msg.sender);
        if (epoch == 0 || checkpointHash == bytes32(0)) revert InvalidCheckpoint();
        if (epoch <= lastAnchoredEpoch) {
            if (checkpoints[epoch] != bytes32(0)) revert CheckpointAlreadyAnchored(epoch);
            revert CheckpointNotMonotonic(epoch, lastAnchoredEpoch);
        }

        checkpoints[epoch] = checkpointHash;
        lastAnchoredEpoch = epoch;
        emit CheckpointAnchored(epoch, checkpointHash, msg.sender, block.timestamp);
    }

    /// @notice Returns the anchored checkpoint hash for an epoch, or zero.
    function checkpointAt(uint64 epoch) external view returns (bytes32) {
        return checkpoints[epoch];
    }
}

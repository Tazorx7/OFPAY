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

    event TransactionRegistered(bytes32 indexed txId, address indexed submitter, uint256 timestamp);

    /// @notice The backend account permitted to submit reconciled transaction IDs.
    /// @dev Immutable: MVP has no on-chain administrator or key-rotation method.
    address public immutable backendSigner;

    mapping(bytes32 txId => bool isRegistered) private registered;

    constructor(address backendSigner_) {
        if (backendSigner_ == address(0)) revert InvalidBackendSigner();
        backendSigner = backendSigner_;
    }

    /// @notice Records a reconciled OFPAY transaction exactly once.
    /// @param txId The 32-byte SHA-256 transaction ID computed by the payment engine.
    function registerTransaction(bytes32 txId) external {
        if (msg.sender != backendSigner) revert Unauthorized(msg.sender);
        if (registered[txId]) revert AlreadyRegistered(txId);

        registered[txId] = true;
        emit TransactionRegistered(txId, msg.sender, block.timestamp);
    }

    /// @notice Returns whether the transaction ID has been recorded.
    function isRegistered(bytes32 txId) external view returns (bool) {
        return registered[txId];
    }
}

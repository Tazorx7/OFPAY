// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.24;

import {OfpayTransactionNotary} from "../src/OfpayTransactionNotary.sol";

interface Vm {
    struct Log {
        bytes32[] topics;
        bytes data;
        address emitter;
    }

    function assume(bool condition) external pure;
    function prank(address sender) external;
    function recordLogs() external;
    function getRecordedLogs() external returns (Log[] memory);
    function warp(uint256 timestamp) external;
}

/// @dev Foundry's well-known cheatcode address, kept local so the test has no
/// forge-std dependency.
Vm constant vm = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));

contract UnauthorisedCaller {
    function register(OfpayTransactionNotary notary, bytes32 txId)
        external
        returns (bool ok, bytes memory reason)
    {
        return address(notary)
            .call(abi.encodeCall(OfpayTransactionNotary.registerTransaction, (txId)));
    }

    function anchor(OfpayTransactionNotary notary, uint64 epoch, bytes32 checkpointHash)
        external
        returns (bool ok, bytes memory reason)
    {
        return address(notary)
            .call(abi.encodeCall(OfpayTransactionNotary.anchorCheckpoint, (epoch, checkpointHash)));
    }
}

contract ZeroSignerDeployer {
    function deploy() external returns (OfpayTransactionNotary notary) {
        notary = new OfpayTransactionNotary(address(0));
    }
}

/// @dev Self-contained Foundry tests: no production dependency on forge-std.
contract OfpayTransactionNotaryTest {
    bytes32 private constant TX_ID = keccak256("ofpay-test-transaction");
    bytes32 private constant CHECKPOINT_HASH = keccak256("ofpay-checkpoint-epoch-1");
    bytes32 private constant OTHER_CHECKPOINT_HASH = keccak256("ofpay-checkpoint-epoch-2");

    function _selector(bytes memory reason) private pure returns (bytes4 selector) {
        require(reason.length >= 4, "missing revert selector");
        assembly {
            selector := mload(add(reason, 0x20))
        }
    }

    function _register(OfpayTransactionNotary notary, bytes32 txId)
        private
        returns (bool ok, bytes memory reason)
    {
        return address(notary)
            .call(abi.encodeCall(OfpayTransactionNotary.registerTransaction, (txId)));
    }

    function _anchor(OfpayTransactionNotary notary, uint64 epoch, bytes32 checkpointHash)
        private
        returns (bool ok, bytes memory reason)
    {
        return address(notary)
            .call(abi.encodeCall(OfpayTransactionNotary.anchorCheckpoint, (epoch, checkpointHash)));
    }

    function testRegistersOnceForBackendSigner() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.registerTransaction(TX_ID);
        require(notary.isRegistered(TX_ID), "transaction was not recorded");
    }

    function testRejectsZeroBackendSigner() external {
        ZeroSignerDeployer deployer = new ZeroSignerDeployer();
        (bool ok, bytes memory reason) =
            address(deployer).call(abi.encodeCall(ZeroSignerDeployer.deploy, ()));
        require(!ok, "zero signer was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.InvalidBackendSigner.selector,
            "wrong constructor revert selector"
        );
    }

    function testRejectsZeroTransactionId() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        (bool ok, bytes memory reason) = _register(notary, bytes32(0));
        require(!ok, "zero transaction id was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.InvalidTransactionId.selector,
            "wrong zero-id revert selector"
        );
        require(!notary.isRegistered(bytes32(0)), "zero transaction id was recorded");
    }

    function testRejectsDuplicateRegistration() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.registerTransaction(TX_ID);

        (bool ok, bytes memory reason) = _register(notary, TX_ID);
        require(!ok, "duplicate was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.AlreadyRegistered.selector,
            "wrong duplicate revert selector"
        );
        require(notary.isRegistered(TX_ID), "original registration changed");
    }

    function testRejectsUnauthorisedCaller() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        UnauthorisedCaller attacker = new UnauthorisedCaller();
        (bool ok, bytes memory reason) = attacker.register(notary, TX_ID);
        require(!ok, "unauthorised caller was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.Unauthorized.selector,
            "wrong unauthorised revert selector"
        );
        require(!notary.isRegistered(TX_ID), "unauthorised transaction was recorded");
    }

    function testFuzzRegistersAnyNonZeroTransactionId(bytes32 txId) external {
        vm.assume(txId != bytes32(0));
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.registerTransaction(txId);
        require(notary.isRegistered(txId), "fuzzed transaction was not recorded");
    }

    function testFuzzRejectsAnyNonSigner(address caller, bytes32 txId) external {
        vm.assume(caller != address(this));
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));

        vm.prank(caller);
        (bool ok, bytes memory reason) = _register(notary, txId);
        require(!ok, "non-signer was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.Unauthorized.selector,
            "wrong non-signer revert selector"
        );
        require(!notary.isRegistered(txId), "non-signer transaction was recorded");
    }

    function testAnchorsCheckpointsInMonotonicEpochs() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));

        notary.anchorCheckpoint(1, CHECKPOINT_HASH);
        require(notary.checkpointAt(1) == CHECKPOINT_HASH, "checkpoint was not stored");
        require(notary.lastAnchoredEpoch() == 1, "last epoch was not advanced");

        notary.anchorCheckpoint(2, OTHER_CHECKPOINT_HASH);
        require(notary.checkpointAt(2) == OTHER_CHECKPOINT_HASH, "second checkpoint was not stored");
        require(notary.lastAnchoredEpoch() == 2, "last epoch did not advance");
        require(notary.checkpointAt(1) == CHECKPOINT_HASH, "earlier checkpoint changed");
    }

    function testFuzzAnchorsMonotonicCheckpointEpochs(
        uint64 firstEpoch,
        uint64 delta,
        bytes32 firstHash,
        bytes32 secondHash
    ) external {
        vm.assume(firstEpoch > 0 && firstEpoch < type(uint64).max - 300);
        vm.assume(delta < 300);
        vm.assume(firstHash != bytes32(0) && secondHash != bytes32(0));

        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        uint64 secondEpoch = firstEpoch + delta + 1;

        notary.anchorCheckpoint(firstEpoch, firstHash);
        notary.anchorCheckpoint(secondEpoch, secondHash);

        require(notary.checkpointAt(firstEpoch) == firstHash, "first checkpoint changed");
        require(notary.checkpointAt(secondEpoch) == secondHash, "second checkpoint was not stored");
        require(notary.lastAnchoredEpoch() == secondEpoch, "last epoch did not advance");
    }

    function testRejectsDuplicateAndNonMonotonicCheckpoints() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.anchorCheckpoint(1, CHECKPOINT_HASH);

        (bool ok, bytes memory reason) = _anchor(notary, 1, OTHER_CHECKPOINT_HASH);
        require(!ok, "duplicate epoch was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.CheckpointAlreadyAnchored.selector,
            "wrong duplicate-epoch revert selector"
        );
        require(notary.checkpointAt(1) == CHECKPOINT_HASH, "original checkpoint changed");

        (ok, reason) = _anchor(notary, 0, OTHER_CHECKPOINT_HASH);
        require(!ok, "epoch zero was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.InvalidCheckpoint.selector,
            "wrong epoch-zero revert selector"
        );

        (ok, reason) = _anchor(notary, 2, bytes32(0));
        require(!ok, "zero hash was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.InvalidCheckpoint.selector,
            "wrong zero-hash revert selector"
        );

        notary.anchorCheckpoint(3, OTHER_CHECKPOINT_HASH);
        (ok, reason) = _anchor(notary, 2, CHECKPOINT_HASH);
        require(!ok, "lower epoch was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.CheckpointNotMonotonic.selector,
            "wrong non-monotonic revert selector"
        );
    }

    function testRejectsUnauthorisedCheckpoint() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        UnauthorisedCaller attacker = new UnauthorisedCaller();
        (bool ok, bytes memory reason) = attacker.anchor(notary, 1, CHECKPOINT_HASH);
        require(!ok, "unauthorised anchor was accepted");
        require(
            _selector(reason) == OfpayTransactionNotary.Unauthorized.selector,
            "wrong unauthorised-anchor revert selector"
        );
        require(notary.checkpointAt(1) == bytes32(0), "unauthorised checkpoint was stored");
        require(notary.lastAnchoredEpoch() == 0, "unauthorised anchor advanced the epoch");
    }

    function testEmitsRegistrationEvent() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        vm.warp(1_700_000_000);
        vm.recordLogs();
        notary.registerTransaction(TX_ID);

        Vm.Log[] memory logs = vm.getRecordedLogs();
        require(logs.length == 1, "expected one registration event");
        require(logs[0].emitter == address(notary), "wrong registration emitter");
        require(logs[0].topics.length == 3, "wrong registration topic count");
        require(
            logs[0].topics[0] == keccak256("TransactionRegistered(bytes32,address,uint256)"),
            "wrong registration event signature"
        );
        require(logs[0].topics[1] == TX_ID, "wrong registered tx id");
        require(
            logs[0].topics[2] == bytes32(uint256(uint160(address(this)))),
            "wrong registration submitter"
        );
        require(
            abi.decode(logs[0].data, (uint256)) == 1_700_000_000, "wrong registration timestamp"
        );
    }

    function testEmitsCheckpointEvent() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        vm.warp(1_700_000_100);
        vm.recordLogs();
        notary.anchorCheckpoint(1, CHECKPOINT_HASH);

        Vm.Log[] memory logs = vm.getRecordedLogs();
        require(logs.length == 1, "expected one checkpoint event");
        require(logs[0].emitter == address(notary), "wrong checkpoint emitter");
        require(logs[0].topics.length == 3, "wrong checkpoint topic count");
        require(
            logs[0].topics[0] == keccak256("CheckpointAnchored(uint64,bytes32,address,uint256)"),
            "wrong checkpoint event signature"
        );
        require(uint64(uint256(logs[0].topics[1])) == 1, "wrong checkpoint epoch");
        require(
            logs[0].topics[2] == bytes32(uint256(uint160(address(this)))),
            "wrong checkpoint submitter"
        );
        (bytes32 checkpointHash, uint256 timestamp) = abi.decode(logs[0].data, (bytes32, uint256));
        require(checkpointHash == CHECKPOINT_HASH, "wrong checkpoint hash");
        require(timestamp == 1_700_000_100, "wrong checkpoint timestamp");
    }
}

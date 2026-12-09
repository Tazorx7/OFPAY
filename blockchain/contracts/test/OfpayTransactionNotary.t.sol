// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.24;

import {OfpayTransactionNotary} from "../src/OfpayTransactionNotary.sol";

contract UnauthorisedCaller {
    function register(OfpayTransactionNotary notary, bytes32 txId) external returns (bool) {
        try notary.registerTransaction(txId) {
            return true;
        } catch {
            return false;
        }
    }

    function anchor(OfpayTransactionNotary notary, uint64 epoch, bytes32 checkpointHash)
        external
        returns (bool)
    {
        try notary.anchorCheckpoint(epoch, checkpointHash) {
            return true;
        } catch {
            return false;
        }
    }
}

/// @dev Self-contained Foundry tests: no production dependency on forge-std.
contract OfpayTransactionNotaryTest {
    bytes32 private constant TX_ID = keccak256("ofpay-test-transaction");
    bytes32 private constant CHECKPOINT_HASH = keccak256("ofpay-checkpoint-epoch-1");
    bytes32 private constant OTHER_CHECKPOINT_HASH = keccak256("ofpay-checkpoint-epoch-2");

    function testRegistersOnceForBackendSigner() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.registerTransaction(TX_ID);
        require(notary.isRegistered(TX_ID), "transaction was not recorded");
    }

    function testRejectsDuplicateRegistration() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.registerTransaction(TX_ID);

        try notary.registerTransaction(TX_ID) {
            revert("duplicate was accepted");
        } catch (bytes memory) {
            require(notary.isRegistered(TX_ID), "original registration changed");
        }
    }

    function testRejectsUnauthorisedCaller() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        UnauthorisedCaller attacker = new UnauthorisedCaller();
        require(!attacker.register(notary, TX_ID), "unauthorised caller was accepted");
        require(!notary.isRegistered(TX_ID), "unauthorised transaction was recorded");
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

    function testRejectsDuplicateAndNonMonotonicCheckpoints() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        notary.anchorCheckpoint(1, CHECKPOINT_HASH);

        try notary.anchorCheckpoint(1, OTHER_CHECKPOINT_HASH) {
            revert("duplicate epoch was accepted");
        } catch (bytes memory) {
            require(notary.checkpointAt(1) == CHECKPOINT_HASH, "original checkpoint changed");
        }

        try notary.anchorCheckpoint(0, OTHER_CHECKPOINT_HASH) {
            revert("epoch zero was accepted");
        } catch (bytes memory) {}

        try notary.anchorCheckpoint(3, bytes32(0)) {
            revert("zero hash was accepted");
        } catch (bytes memory) {}
    }

    function testRejectsUnauthorisedCheckpoint() external {
        OfpayTransactionNotary notary = new OfpayTransactionNotary(address(this));
        UnauthorisedCaller attacker = new UnauthorisedCaller();
        require(!attacker.anchor(notary, 1, CHECKPOINT_HASH), "unauthorised anchor was accepted");
        require(notary.checkpointAt(1) == bytes32(0), "unauthorised checkpoint was stored");
        require(notary.lastAnchoredEpoch() == 0, "unauthorised anchor advanced the epoch");
    }
}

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
}

/// @dev Self-contained Foundry tests: no production dependency on forge-std.
contract OfpayTransactionNotaryTest {
    bytes32 private constant TX_ID = keccak256("ofpay-test-transaction");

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
}

// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.24;

import {OfpayTransactionNotary} from "../src/OfpayTransactionNotary.sol";

interface Vm {
    function envAddress(string calldata name) external returns (address value);
    function envUint(string calldata name) external returns (uint256 value);
    function startBroadcast(uint256 privateKey) external;
    function stopBroadcast() external;
}

/// @dev Foundry's well-known cheatcode address. Keeping this interface local
/// avoids a runtime dependency in the production contract.
Vm constant vm = Vm(address(uint160(uint256(keccak256("hevm cheat code")))));

contract Deploy {
    function run() external returns (OfpayTransactionNotary notary) {
        address backendSigner = vm.envAddress("BACKEND_SIGNER_ADDRESS");
        uint256 deployerPrivateKey = vm.envUint("DEPLOYER_PRIVATE_KEY");

        vm.startBroadcast(deployerPrivateKey);
        notary = new OfpayTransactionNotary(backendSigner);
        vm.stopBroadcast();
    }
}

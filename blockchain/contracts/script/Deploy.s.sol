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
    error ChainIdMismatch(uint256 expected, uint256 actual);
    error InvalidBackendSigner();
    error InvalidDeployerKey();
    error DeploymentFailed();
    error BackendSignerMismatch(address expected, address actual);

    function run() external returns (OfpayTransactionNotary notary) {
        uint256 expectedChainId = vm.envUint("EXPECTED_CHAIN_ID");
        address backendSigner = vm.envAddress("BACKEND_SIGNER_ADDRESS");
        uint256 deployerPrivateKey = vm.envUint("DEPLOYER_PRIVATE_KEY");

        // Preflight before broadcasting: a wrong chain or unusable signer would
        // otherwise deploy a contract the backend can never use.
        if (block.chainid != expectedChainId) {
            revert ChainIdMismatch(expectedChainId, block.chainid);
        }
        if (backendSigner == address(0)) revert InvalidBackendSigner();
        if (deployerPrivateKey == 0) revert InvalidDeployerKey();

        vm.startBroadcast(deployerPrivateKey);
        notary = new OfpayTransactionNotary(backendSigner);
        vm.stopBroadcast();

        // Post-deploy verification: fail loudly instead of handing back an
        // address whose code or immutable signer is not what we intended.
        if (address(notary).code.length == 0) revert DeploymentFailed();
        address deployedSigner = notary.backendSigner();
        if (deployedSigner != backendSigner) {
            revert BackendSignerMismatch(backendSigner, deployedSigner);
        }
    }
}

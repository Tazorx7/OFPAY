# OFPAY blockchain notary

The Besu/QBFT network is a notary for transactions the backend API has already
reconciled. It does not validate balances, signatures, allowances or disputes.
The contract stores only a `bytes32 txId` and emits an event.

## Local verification

Install [Foundry](https://book.getfoundry.sh/getting-started/installation), then:

```bash
cd blockchain/contracts
forge fmt --check
forge build
forge test
```

## Deploy to Besu

1. Copy the root `.env.example` to `.env` and fill in the Besu RPC URL, a
   funded deployer private key, and the backend signer address.
2. Load those values in your shell using your approved secret-management
   workflow (or, for a local development network only, run
   `set -a; source ../../.env; set +a` from `blockchain/contracts` to load the .env variables into your local environment).
3. Deploy with:

```bash
cd blockchain/contracts
forge script script/Deploy.s.sol:Deploy \
  --rpc-url "$BESU_RPC_URL" \
  --broadcast
```

Record the deployed address as `OFPAY_NOTARY_ADDRESS` in the backend's secret
configuration. DO NOT commit `.env`, private keys or a deployed production
address to this repository.

The deployer account creates the contract. `BACKEND_SIGNER_ADDRESS` is the
separate account allowed to call `registerTransaction(bytes32)` afterwards.

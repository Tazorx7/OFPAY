# OFPAY blockchain notary

The Besu/QBFT network is a notary for transactions the backend API has already
reconciled. It does not validate balances, signatures, allowances or disputes.
The contract stores only a `bytes32 txId` and emits an event.

## Local QBFT network deployment

OFPAY uses the official Besu Developer Quickstart to generate a local private
network with four QBFT validators and a separate RPC node. The generated
network lives in `blockchain/network/`, which is ignored by Git because it
contains validator keys and mutable chain data.

### Requirements

- Docker Desktop running.
- Node.js and npm installed.
- At least 6 GB available to Docker for the full Quickstart stack.

### Generate the network

From the repository's `blockchain/` directory, run this once:

```bash
npx @consensys/besu-dev-quickstart \
  --networkType private \
  --outputPath ./network \
  --otel false \
  --chainlens false
```

The generator creates the validator identities, a matching genesis file, Docker
Compose configuration, and lifecycle scripts. Do not commit or share generated
private keys.

### Start and verify the network

```bash
cd network
./run.sh
./list.sh
```

The RPC endpoint is normally `http://localhost:8545`; the Quickstart chain ID
is `1337`. Check that the private network is healthy:

```bash
curl -sS -X POST http://localhost:8545 \
  -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","method":"eth_chainId","params":[],"id":1}'

curl -sS -X POST http://localhost:8545 \
  -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":2}'

curl -sS -X POST http://localhost:8545 \
  -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","method":"qbft_getValidatorsByBlockNumber","params":["latest"],"id":3}'
```

Expected results:

- `eth_chainId` returns `0x539` (decimal `1337`).
- `eth_blockNumber` returns a nonzero block number that rises over time.
- `qbft_getValidatorsByBlockNumber` returns four validator addresses.

### Inspect the network in Besu Explorer

The Quickstart also starts a local web dashboard at
[http://localhost:25000/](http://localhost:25000/). If the root address does
not redirect automatically, use
[http://localhost:25000/explorer](http://localhost:25000/explorer).

Besu Explorer lets the team inspect the private network visually, including
blocks, submitted transactions, deployed contracts, nodes, and QBFT validators.
It is useful for demonstrating that the OFPAY notary deployment and later
`registerTransaction` calls reached the chain.

### Lifecycle

Run these from `blockchain/network/`:

```bash
./stop.sh     # Stop the network while retaining its local state.
./resume.sh   # Start it again with the retained state.
./restart.sh  # Restart the generated services.
./remove.sh   # Remove the generated local network and its state.
```

`remove.sh` destroys the local chain. Contracts deployed to that generated
network no longer exist after removal and must be deployed again. Keep the RPC
endpoint on localhost; do not expose port 8545, validator keys, or generated
Quickstart accounts to the public internet.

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

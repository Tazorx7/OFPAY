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

## Deploy and test the notary

Start the local QBFT network and complete the verification above before
deploying. The following accounts are only for the local Quickstart chain.
Never reuse them on a public Ethereum network or in production.

### Create local deployment accounts

Create two disposable accounts with Foundry:

```bash
# Run from the repository root.
cast wallet new
cast wallet new
```

Use the first account as the **deployer** and the second as the **backend
signer**. Save each private key in a password manager or another local secret
store. Do not paste keys into a terminal transcript, issue, pull request, or
chat.

The Quickstart includes pre-funded local test accounts. Fund both newly created
accounts from one of them before deployment: the deployer creates the contract
and the backend signer later submits `registerTransaction` calls.

### Fund the local accounts

From `blockchain/network/`, print one pre-funded Quickstart test key locally:

```bash
node -e 'const g=require("./config/besu/genesis.json"); for (const a of Object.values(g.alloc)) if (a.privateKey) { console.log("0x" + a.privateKey.replace(/^0x/, "")); break }'
```

Copy the displayed key into the following commands. It is valid only for this
local test chain; do not share it or use it on any public network. From the
repository root, load your `.env` and fund both OFPAY accounts:

```bash
set -a; source .env; set +a
DEPLOYER_ADDRESS=$(cast wallet address --private-key "$DEPLOYER_PRIVATE_KEY")

cast send "$DEPLOYER_ADDRESS" \
  --value 1ether \
  --private-key 0x<quickstart-prefunded-test-key> \
  --rpc-url "$BESU_RPC_URL"

cast send "$BACKEND_SIGNER_ADDRESS" \
  --value 1ether \
  --private-key 0x<quickstart-prefunded-test-key> \
  --rpc-url "$BESU_RPC_URL"
```

If a deployment was already broadcast before the deployer was funded, it can
be mined after the funding transfer completes. Check its receipt using the
transaction hash printed by Foundry.

### Configure the local environment

The root `.env` is ignored by Git. Create it only if it does not already
exist:

```bash
# Run from the repository root.
test -e .env || cp .env.example .env
chmod 600 .env
```

Set these values in `.env` with your local account details:

```dotenv
BESU_RPC_URL=http://127.0.0.1:8545
DEPLOYER_PRIVATE_KEY=0x<deployer-private-key>
EXPECTED_CHAIN_ID=<1337>
BACKEND_SIGNER_ADDRESS=0x<backend-signer-address>
BACKEND_SIGNER_PRIVATE_KEY=0x<backend-signer-private-key>
OFPAY_NOTARY_ADDRESS=
```

Load the file and check the non-secret values before deployment:

```bash
set -a; source .env; set +a
cast chain-id --rpc-url "$BESU_RPC_URL"
cast wallet address --private-key "$DEPLOYER_PRIVATE_KEY"
cast wallet address --private-key "$BACKEND_SIGNER_PRIVATE_KEY"
printf '%s\n' "$BACKEND_SIGNER_ADDRESS"
```

The chain ID must be `1337`, and the final two backend-signer addresses must
match exactly.

The private key is needed by the Foundry deploy script and is acceptable in a
local devnet `.env`. A deployment keeps it in Vault instead: the API reads it
from `OFPAY_VAULT_*` (see the *Signer key* section of
[`services/api/README.md`](../services/api/README.md#signer-key)) and only
`BACKEND_SIGNER_ADDRESS` is public.

### Compile, test, and deploy

```bash
# From the repository root:
cd blockchain/contracts
forge fmt --check
forge build
forge test

forge script script/Deploy.s.sol:Deploy \
  --rpc-url "$BESU_RPC_URL" \
  --broadcast \
  --slow
```

The script refuses to broadcast unless `EXPECTED_CHAIN_ID` matches the RPC
chain, `BACKEND_SIGNER_ADDRESS` is non-zero and `DEPLOYER_PRIVATE_KEY` is set.
After deployment it re-checks that the contract has bytecode and that
`backendSigner()` equals `BACKEND_SIGNER_ADDRESS`, so a bad deployment fails
immediately instead of producing an unusable notary address.

Foundry prints a `Deployed to:` address. Copy that value into
`OFPAY_NOTARY_ADDRESS` in the root `.env`, then verify the deployed bytecode
and configured backend signer:

```bash
cast code "$OFPAY_NOTARY_ADDRESS" --rpc-url "$BESU_RPC_URL"

cast call "$OFPAY_NOTARY_ADDRESS" \
  'backendSigner()(address)' \
  --rpc-url "$BESU_RPC_URL"
```

The first command must return bytecode rather than `0x`; the second must return
`BACKEND_SIGNER_ADDRESS`.

### Smoke-test a transaction registration

Use the backend signer to register one throwaway 32-byte transaction ID
(`registerTransaction` rejects `bytes32(0)`):

```bash
TEST_TX_ID=0x1111111111111111111111111111111111111111111111111111111111111111

cast send "$OFPAY_NOTARY_ADDRESS" \
  'registerTransaction(bytes32)' \
  "$TEST_TX_ID" \
  --private-key "$BACKEND_SIGNER_PRIVATE_KEY" \
  --rpc-url "$BESU_RPC_URL"

cast call "$OFPAY_NOTARY_ADDRESS" \
  'isRegistered(bytes32)(bool)' \
  "$TEST_TX_ID" \
  --rpc-url "$BESU_RPC_URL"
```

The final call must return `true`. The registration transaction and contract
can also be inspected in Besu Explorer at
[http://localhost:25000/](http://localhost:25000/).

The deployer creates the contract. `BACKEND_SIGNER_ADDRESS` is the separate
account allowed to call `registerTransaction(bytes32)` afterwards. Do not
commit `.env`, private keys, or a production deployment address.

### Run the API chain worker

With those values in `.env` the Axum service starts the chain worker
(`services/api/src/chain.rs`, `docs/architecture.md` §4.7). It submits held
outbox rows with `registerTransaction(bytes32)`, polls receipts every 5 s, and
settles a payment once its receipt is mined — one inclusion block is enough under
QBFT finality. `OFPAY_CHAIN_CONFIRMATIONS` (default 1) and
`OFPAY_CHAIN_GAS_LIMIT` (default 100,000) tune the worker. Without
`BESU_RPC_URL`, `OFPAY_NOTARY_ADDRESS` and a signer source the worker is
disabled and the API logs a warning; a partial set is a startup error. The signer
is either `BACKEND_SIGNER_PRIVATE_KEY` (as above, local development) or Vault —
deployments set `OFPAY_VAULT_ADDR` and a credential instead, so the key never
enters the API environment; see the *Signer key* section of
[`services/api/README.md`](../services/api/README.md#signer-key). The worker
requires no `forge`/`cast` at runtime.

### Integrity audit

The chain only helps if something checks it. The API diffs the database against
the notary every `OFPAY_CHAIN_AUDIT_INTERVAL_SECS` (default `300`; `0` disables
the timer) and on demand with `GET /blockchain/audit` (app admin). It reads the
notary's `TransactionRegistered` logs with `eth_getLogs` and flags a confirmed
record with no registration (or a block/hash mismatch), a reconciled row without
a confirmed record, and a registration the backend does not know or has parked
on a terminal state. An in-flight `BLOCKCHAIN_SUBMISSION` registration is
expected and not flagged. A pruned node returns only its retained log window, so
point the audit at a node that keeps the full history.

### Checkpoint anchors

Every `OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS` (default `900`; `0` disables
anchoring) the worker commits the reconciled `tx_id` set to a root and calls
`anchorCheckpoint(epoch, checkpointHash)` when the root changed. Epochs are
strictly increasing and each is written once, the hashes link through
`previous_hash`, and a submitted anchor is confirmed through its receipt and
`checkpointAt`. The audit re-derives each root/hash, reads `checkpointAt` and
requires every committed `tx_id` to remain confirmed, so a rewritten database no
longer matches the anchor. `GET /blockchain/checkpoints` (app admin) lists the
rows.

### Automated live smoke test

The API carries an ignored integration test that drives the real `BesuClient`
(not the mock) against this network: it seeds a due payment, submits
`registerTransaction(bytes32)`, polls the receipt and asserts the reserve moves
to the recipient, `isRegistered(tx_id)` is true, and the DB↔chain audit re-reads
the notary's logs clean for that transaction. With the network up, the notary
deployed, and a fresh database:

```bash
# From the repository root, with BESU_RPC_URL, OFPAY_NOTARY_ADDRESS and
# BACKEND_SIGNER_PRIVATE_KEY exported (see .env above):
DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test \
  cargo test -p ofpay-api --test chain_flow -- --ignored live_
```

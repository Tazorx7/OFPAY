# Android device testing and demo hosting

Practical runbook for installing OFPAY on real Android phones and running the
two-device acceptance flow (E3). For the product-level test plan see
[`MOBILE_INTEGRATION.md`](MOBILE_INTEGRATION.md) §8; for the remaining-work
matrix see [`MOBILE_REMAINING.md`](MOBILE_REMAINING.md).

## 1. What must be hosted

| Component | Needed for | Network exposure |
| --- | --- | --- |
| PostgreSQL + `ofpay-api` | Sign-in, device enrolment, issuer/device keys, allowances, `POST /transactions/sync`, status/history | Reachable by the test phones over **HTTPS** (or see the USB lab option below) |
| Besu/QBFT network + `OfpayTransactionNotary` + API chain worker | Moving a synced payment from `BLOCKCHAIN_SUBMISSION` to `RECONCILED` (real transaction hash, settlement, audit, checkpoints) | Keep RPC and validator ports **private**; the API host reaches the RPC endpoint |
| HashiCorp Vault (optional for a demo) | Production-style signer key custody | Private/HTTPS; local demos may use the inline signer key only on a disposable chain |

**Answer to “do we need to host the nodes?”**

- **For a first phone test you need the API + database hosted somewhere the
  phones can reach, with HTTPS.** Without it the app can install and open, but
  cannot register/sign in, enrol, fetch keys or get an allowance. The API is
  also where sync happens.
- **You do not need blockchain nodes for the offline QR / verification test.**
  A synced payment is admitted and sits at `BLOCKCHAIN_SUBMISSION` with its
  outbox row `held`; the recipient still cannot be shown `RECONCILED`. That is
  enough to test signing, camera scanning, airplane-mode verification, sync
  admission and double-spend review creation.
- **For the full `RECONCILED` flow you do need a chain.** The documented demo
  uses the Besu Developer Quickstart QBFT network (four validators + RPC node;
  Docker needs at least 6 GB) and the notary contract from [`../blockchain/README.md`](../blockchain/README.md).
  It can run on the same private host as the API; expose only the HTTPS API
  through a reverse proxy, never port 8545 or validator keys. The API needs
  `BESU_RPC_URL`, `OFPAY_NOTARY_ADDRESS` and one signer source
  (`BACKEND_SIGNER_PRIVATE_KEY` for local development or Vault) to start its
  chain worker. Without those three, the worker stays off and payments remain
  `BLOCKCHAIN_SUBMISSION`/`held`.

Minimum rule of thumb: **one server** running Postgres + API behind HTTPS is
required for distributed testers; add Besu/QBFT + notary + chain worker on that
server (or a private sibling) when settlement is part of the test.

## 2. Start the backend

The API starts migrations itself, but the demo users in `database/seeds/` are
not migrations and must be applied once:

```bash
export DATABASE_URL='postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test'
for f in database/migrations/*.sql; do
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"
done
for f in database/seeds/*.sql; do
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"
done
```

Then run the API as described in [`../services/api/README.md`](../services/api/README.md#run):

```bash
export DATABASE_URL='postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test'
export OFPAY_BIND='127.0.0.1:8080'                 # put an HTTPS reverse proxy in front for remote testers
export OFPAY_ISSUER_SEED='<base64 32-byte Ed25519 seed>'
export OFPAY_CHAIN_CONTEXT='ofpay-devnet'
export OFPAY_INITIAL_ADMINS='phone=+233200000003;login=Tazorx7'
# Optional: for faster acceptance runs
# export OFPAY_CONTEST_WINDOW_SECS=15
cargo run -p ofpay-api
```

- Never commit `.env` or real keys. The issuer seed is what signs allowances;
  without it `POST /allowances` returns `INTERNAL`.
- Demo accounts from `database/seeds/0001_demo_users.sql`:
  `+233200000001` / `ofpay-demo-a` (Ama),
  `+233200000002` / `ofpay-demo-b` (Kwame),
  `+233200000003` / `ofpay-demo-admin` (admin).
- A review needs **2 of 3** admin votes. The seed creates users, not admins;
  list every bootstrap admin you want in `OFPAY_INITIAL_ADMINS` (or add another
  via `POST /admins` using the first admin's token).
- For the full flow also export `BESU_RPC_URL`, `OFPAY_NOTARY_ADDRESS` and
  exactly one of `BACKEND_SIGNER_PRIVATE_KEY` / `OFPAY_VAULT_*` as shown in
  [`../blockchain/README.md`](../blockchain/README.md) and the API README.

The API is HTTP on its bind address. For distributed testers put an HTTPS
reverse proxy in front of it; the Android client rejects plain HTTP except for
the loopback/emulator hosts listed in `apps/mobile/lib/core/api_config.dart`.

## 3. Build the APK

### Prerequisites (D0)

Use the CI baseline if possible: Flutter **3.47.5**, Rust **1.99.0**, JDK 17,
Android SDK command-line tools, and NDK **26.3.11579264**. One-time setup:

```bash
# Rust Android targets and cargo-ndk
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked

# Android SDK/NDK (install Android Studio or command-line tools, then:)
sdkmanager --licenses
sdkmanager "platform-tools" "platforms;android-36" "build-tools;36.0.0" "ndk;26.3.11579264"
flutter config --android-sdk "$ANDROID_HOME"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/26.3.11579264"
flutter doctor
```

Adjust `platforms`/`build-tools` to the versions Flutter requests if
`sdkmanager` reports a different latest platform. `flutter doctor` must show
the Android toolchain as available before building.

### Build with the checked-in script (A1)

```bash
# Lab phone over USB with adb reverse (debug; see §4)
apps/mobile/tool/build_android.sh --debug \
  --api-base-url http://127.0.0.1:8080

# Tester phones reaching a hosted HTTPS API
apps/mobile/tool/build_android.sh --debug \
  --api-base-url https://api.example.com

# Signed release build (requires apps/mobile/android/key.properties)
apps/mobile/tool/build_android.sh --release \
  --api-base-url https://api.example.com
```

The script cross-compiles `libpayment_engine_ffi.so` for `arm64-v8a`,
`armeabi-v7a` and `x86_64` into the gitignored
`android/app/src/main/jniLibs/`, runs `flutter pub get`, and then
`flutter build apk`. Output is
`apps/mobile/build/app/outputs/flutter-apk/app-debug.apk` or
`app-release.apk`. The CI `android-build` job runs the same steps and uploads
`app-debug-apk` as a workflow artifact.

**Important:** the default debug URL is `http://10.0.2.2:8080`, which is the
Android **emulator** alias. A debug APK built without `--api-base-url` will
not reach a laptop from a physical phone. Build with the reachable URL (and
`http://127.0.0.1:8080` only together with `adb reverse`).

Release builds need `apps/mobile/android/key.properties` pointing at a
gitignored keystore; the build fails closed without it rather than falling
back to the debug key. Release builds also require an `https://` URL.

## 4. Connect the phones

### Distributed testers (hosted API)

Give testers the APK built with `--api-base-url https://<host>` and install it
with “install unknown apps” enabled (debug APK) or via your normal release
channel. `GET https://<host>/healthz` should return 200 first. No USB or
`adb reverse` is needed.

### Local lab (two phones + one laptop)

Keep the API on `127.0.0.1:8080` (and Postgres local), forward each phone's
loopback to the host, and install the debug APK built with
`--api-base-url http://127.0.0.1:8080`:

```bash
adb devices
adb -s <phone-serial> reverse tcp:8080 tcp:8080
adb -s <phone-serial> install -r apps/mobile/build/app/outputs/flutter-apk/app-debug.apk
```

Repeat the reverse/install for the second phone. The debug manifest permits
cleartext loopback, and `adb reverse` carries the traffic over USB, so this
works without putting the API on the LAN or installing a TLS certificate.
`adb reverse` is USB-only and must be re-applied after a cable reconnect.

## 5. Two-phone acceptance matrix (E3)

Before going offline, each phone must have been online once so it has a fresh
server-time anchor, issuer keys and a cached device key.

1. **Provision online:** sign in on each phone with a demo account (or register
   new ones), enrol the device, verify the wallet, and request an allowance on
   the sender. Show each wallet card once so the other phone can scan/cache
   the wallet ID and key.
2. **Offline payment:** put both phones in airplane mode (or disconnect USB /
   network). Sender creates a payment and shows the `OFPAY1` QR; recipient
   scans it. Expected: `LOCALLY_VERIFIED`, a clearly labelled “not settled”
   state, and matching `tx_id` on both phones.
3. **Clock/expiry checks:** with the device clock moved backwards/forwards,
   the app may show the stored server-time anchor; expired allowances/payments
   must still be rejected against server time. Restarting the app discards the
   in-memory monotonic anchor, so a restart while offline requires one online
   refresh before creating or verifying again.
4. **Sync and status:** reconnect the sender. Auto-sync (or the manual retry)
   should post the batch with one stable `Idempotency-Key`. `POST
   /transactions/sync` should accept it as `BLOCKCHAIN_SUBMISSION` /
   `chain_status: held`. With the chain worker and notary running it should
   move through `submitted`/`confirming` to `RECONCILED`; without the chain it
   stays held. Recipient refreshes history and sees the incoming item with the
   same status (only `RECONCILED` means funds moved).
5. **Double-spend:** submit a conflicting second payment using the same
   allowance/counter or after exhausting the allowance. Expected: one item
   accepted; the conflicting one is frozen as `REVIEW_REQUIRED`, not a second
   credit. Admin resolution requires 2 of 3 admin votes.
6. **Record evidence:** write results, device models, Android versions, QR
   scan time/verify latency and any failures into the E3 matrix/triage log.

Remember: the app is currently signed with a pure-Dart Ed25519 key whose seed
lives in `flutter_secure_storage`; hardware-backed Keystore/StrongBox is a
documented upgrade, not part of this milestone. Do not claim rooted-device
resistance from this build.

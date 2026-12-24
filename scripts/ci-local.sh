#!/usr/bin/env bash
# Local replica of .github/workflows/ci.yml and scheduled-audit.yml.
# Mirrors the required checks when the matching toolchain is installed.
# Requires cargo, rustfmt, clippy and cargo-audit (see the CI pins in ci.yml).
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n==> %s\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

step "Rust: format"
cargo fmt --all -- --check

step "Rust: clippy"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "Rust: tests"
cargo test --workspace --locked

step "Rust: audit"
if ! have cargo-audit; then
  echo "cargo-audit is required: cargo install cargo-audit --version 0.23.0 --locked" >&2
  exit 1
fi
# RUSTSEC-2026-0543 is the time-boxed exception in osv-scanner.toml.
cargo audit --deny warnings --ignore RUSTSEC-2026-0543

if have flutter && have dart; then
  step "Flutter: host engine build, format, analyze, test"
  cargo build -p payment-engine-ffi --locked
  engine_lib="$(pwd)/target/debug/libpayment_engine_ffi.so"
  if [[ "$(uname -s)" == "Darwin" ]]; then
    engine_lib="$(pwd)/target/debug/libpayment_engine_ffi.dylib"
  fi
  (
    cd apps/mobile
    flutter pub get
    dart format --output=none --set-exit-if-changed .
    flutter analyze --fatal-infos --fatal-warnings
    OFPAY_ENGINE_LIB="$engine_lib" flutter test
  )
else
  step "Flutter: skipped (flutter/dart not installed)"
fi

if have forge; then
  step "Contracts: format, build, test"
  (
    cd blockchain/contracts
    forge fmt --check
    forge build --sizes
    forge test -vvv
  )
else
  step "Contracts: skipped (forge not installed)"
fi

if have psql && [[ -n "${DATABASE_URL:-}" ]]; then
  step "Migrations: apply database/migrations/*.sql to DATABASE_URL"
  for f in database/migrations/*.sql; do
    echo "Applying $f"
    psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"
  done
else
  step "Migrations: skipped (psql or DATABASE_URL not available; use a fresh test database)"
fi

if have gitleaks; then
  step "Secrets: gitleaks full history"
  gitleaks git --config .gitleaks.toml .
else
  step "Secrets: skipped (gitleaks not installed)"
fi

step "Android: build with the SDK/NDK and cargo-ndk as in the android-build CI job"
echo "  cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -o apps/mobile/android/app/src/main/jniLibs build -p payment-engine-ffi --release --locked"
echo "  (cd apps/mobile && flutter build apk --debug)"

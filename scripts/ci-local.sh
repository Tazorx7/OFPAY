#!/usr/bin/env bash
# Local replica of .github/workflows/ci.yml for the Rust slice.
# Requires cargo-audit: cargo install cargo-audit --locked
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all
cargo audit

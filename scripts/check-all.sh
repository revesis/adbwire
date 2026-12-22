#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
source scripts/env.sh
scripts/check-env.sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
scripts/check-app.sh
scripts/build-jni.sh

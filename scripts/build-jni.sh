#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/env.sh
bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android30-clang"
export CC_aarch64_linux_android="$bin/aarch64-linux-android30-clang"
export AR_aarch64_linux_android="$bin/llvm-ar"
export RANLIB_aarch64_linux_android="$bin/llvm-ranlib"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release -p adbwire-android --target aarch64-linux-android
so="$CARGO_TARGET_DIR/aarch64-linux-android/release/libadbwire.so"
"$bin/llvm-readelf" -lW "$so" | awk '$1=="LOAD" && $NF=="0x4000" {aligned++} $1=="LOAD" {total++} END {exit !(total && aligned==total)}'
install -Dm644 "$so" "$PWD/app/build/adbwire-jni/arm64-v8a/libadbwire.so"

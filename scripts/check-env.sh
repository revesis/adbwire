#!/usr/bin/env bash
set -eu
source "$(dirname "$0")/env.sh"
missing=0
for tool in java javac rustc cargo adb flutter dart sdkmanager; do
    if ! command -v "$tool"; then
        echo "Missing tool: $tool" >&2
        missing=1
    fi
done
for path in "$ANDROID_HOME"/platforms/android-*/android.jar "$ANDROID_HOME"/build-tools/*/aapt2 "$ANDROID_NDK_HOME"/ndk-build; do
    if [[ ! -f "$path" ]]; then
        echo "Missing SDK component: $path" >&2
        missing=1
    fi
done
if ! rustup target list --installed | grep -qx aarch64-linux-android; then
    echo "Missing Rust Android target" >&2
    missing=1
fi
if command -v podman >/dev/null; then
    podman compose version || echo 'Optional: install a Podman Compose provider.' >&2
fi
exit "$missing"

#!/usr/bin/env bash
# Build and verify the diagnostic APK without changing a connected device.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/env.sh
tools="$ANDROID_HOME/build-tools/36.0.0"
for binary in aapt apksigner; do
    [[ -x "$tools/$binary" ]] || { echo "Missing $tools/$binary" >&2; exit 1; }
done

# Gradle runs scripts/build-jni.sh before packaging.
(cd app/android && ./gradlew --console=plain :app:assembleDebug)
apk=app/build/app/outputs/apk/debug/app-debug.apk
"$tools/apksigner" verify --verbose "$apk"
unzip -tqq "$apk" lib/arm64-v8a/libadbwire.so
info=$("$tools/aapt" dump badging "$apk")
grep -F "package: name='dev.adbwire.adbwire'" <<< "$info"
grep -Fx "sdkVersion:'30'" <<< "$info"
sha256sum "$apk"

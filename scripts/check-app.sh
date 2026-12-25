#!/usr/bin/env bash
# Host-only app checks. No native build, APK installation or device access.
set -eu
cd "$(dirname "$0")/.."
source scripts/env.sh
cd app/android
./gradlew --console=plain :app:testDebugUnitTest :app:lintDebug

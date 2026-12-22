#!/usr/bin/env bash
# Source from Bash. Do not change system-wide SDK or container settings.
_adbwire_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export JAVA_HOME="${JAVA_HOME:-/opt/jdk17}"
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/android-sdk}}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
export FLUTTER_ROOT="${FLUTTER_ROOT:-/opt/flutter}"
export PATH="$FLUTTER_ROOT/bin:$JAVA_HOME/bin:$ANDROID_HOME/cmdline-tools/latest/bin:$PATH:$ANDROID_HOME/platform-tools"
if [[ -x "$_adbwire_root/.tools/compose/bin/podman-compose" ]]; then
    export PODMAN_COMPOSE_PROVIDER="$_adbwire_root/.tools/compose/bin/podman-compose"
fi
# Isolate Flutter's SDK and build-directory settings from other workspaces.
export XDG_CONFIG_HOME="$_adbwire_root/.tools/config"
export FLUTTER_SUPPRESS_ANALYTICS=true
unset _adbwire_root

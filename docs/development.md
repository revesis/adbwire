# Development

Use stable Rust with edition 2024 support and the rustfmt and clippy components. From the repository root:

~~~sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
rustup target add aarch64-linux-android
cargo build --locked -p adbwire-core --target aarch64-linux-android
~~~

Run the full host-side check, including Rust formatting, linting, tests, app host tests and Android lint, and the ARM64 JNI build:

~~~sh
scripts/check-all.sh
~~~

This script does not install an APK or touch a device. The last command in the first block builds a Rust library only. It does not produce a JNI shared library or an APK. The [authenticated transport](transport.md) has host-only tests with `cargo test --locked -p adbwire-transport`, the [route skeleton](route.md) has local tests with `cargo test --locked -p adbwire-route`, the [loopback relay](relay.md) has local tests with `cargo test --locked -p adbwire-relay`, the [membership registry](registry.md) has local tests with `cargo test --locked -p adbwire-registry`, CLI registry management is covered by `cargo test --locked -p adbwire`, bridge port persistence plus authenticated runtime forwarding are covered by `cargo test --locked -p adbwire-bridge`, device control/data forwarding is covered by `cargo test --locked -p adbwire-device`, bridge CLI startup, PKI issuance and device-config generation are covered by `cargo test --locked -p adbwire`, and the development CA is covered by `cargo test --locked -p adbwire-pki`. The Android milestone also needs JDK 17, Android SDK platform and build tools, and an NDK. Keep local tools and device credentials outside version control.

## Local tools

From the repository root, source `scripts/env.sh` in Bash, then run `scripts/check-env.sh`. Override JAVA_HOME, ANDROID_HOME or ANDROID_NDK_HOME before sourcing if needed. Android tool state, including the debug signing key, uses the ignored .tools/config directory for this shell. Back up that key: installed builds only accept updates signed with it. Review and accept applicable SDK licenses yourself with sdkmanager before installing SDK packages.

## Android debug build

After reviewing the Android SDK licenses, install the SDK components, check the host toolchain and build from the repository root:

~~~sh
source scripts/env.sh
sdkmanager "platforms;android-36" "build-tools;36.0.0" "platform-tools" "ndk;28.2.13676358"
scripts/check-env.sh
scripts/check-app.sh
scripts/build-debug.sh
~~~

The Gradle project is `app/android`. Packaging calls `scripts/build-jni.sh` from the repository root; host tests and lint do not need the native library. On a Linux x86_64 host it uses the NDK API 30 ARM64 linker and builds the locked Rust workspace's JNI crate. The generated library lives under `app/build/adbwire-jni/arm64-v8a/`, not in source control. Running this script separately checks the native build and 16 KiB ELF segment alignment without changing the device.

For an updateable Android release, increase both `versionCode` and `versionName` in `app/android/app/build.gradle.kts` before building. Release tags use `vX.Y.Z` or `vX.Y.Z-dev`; publish the ARM64 APK asset (`adbwire-android-arm64.apk` or `adbwire-android-arm64-debug.apk`) together with a matching `SHA256SUMS` entry. GitHub must also expose an asset `sha256:` digest; the app fails closed when either checksum source is missing or disagrees. The app's update tests are host tests and do not exercise Android's installer.

The ARM64 debug output is `app/build/app/outputs/apk/debug/app-debug.apk`. The build script verifies the signature, native library entry, package name and minimum SDK and prints the SHA-256 digest. It does not install the APK. This diagnostic is not a production release. Gradle and `scripts/env.sh` both name NDK 28.2.13676358; change them together.

## Containers

Podman is supported as a Docker alternative. To install an isolated Compose provider without modifying system packages:

~~~sh
python3 -m venv .tools/compose
.tools/compose/bin/pip install podman-compose==1.6.0
source scripts/env.sh
podman compose version
~~~

Follow the [container guide](../deploy/README.md) to build the local management image and run the Compose smoke test. The relay itself is not implemented.

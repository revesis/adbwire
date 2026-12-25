# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

The binding working agreements (ADB compatibility, language ownership, fail-closed rules, device-test approval, evidence reporting) are in AGENTS.md:

@AGENTS.md

## Commands

Run from the repository root. Pass `--locked` to Cargo, as CI does.

```sh
scripts/check-all.sh        # everything host-side: env check, Rust fmt/clippy/tests, app checks, ARM64 JNI build
scripts/check-app.sh        # Android app host tests (Robolectric) and lint; no native build
scripts/build-jni.sh        # libadbwire.so for ARM64; also checks 16 KiB ELF alignment
scripts/build-debug.sh      # JNI + debug APK + verification; does not install it

cargo build --locked -p adbwire                      # the Linux CLI (package `adbwire`, directory crates/cli)
cargo test --locked -p adbwire-relay                 # one crate
cargo test --locked -p adbwire-route --test router invalid_requests   # one integration test, by name substring
cargo test --locked -p adbwire-android --lib scope_must_match         # one unit test
```

The JDK and the Android SDK are not necessarily on `PATH`. Source `scripts/env.sh` before calling Gradle directly. It also points at the debug signing key in the ignored `.tools/config/.android`; a build with another key cannot update installed apps.

```sh
source scripts/env.sh && cd app/android && ./gradlew :app:testDebugUnitTest --tests '*AppModelTest.discovery*'
```

Container deployment: `deploy/prepare.sh` (static musl binary), then `deploy/smoke.sh podman|docker`. CI (`.github/workflows/rust.yml`) covers Rust and the container smoke test only, so app and JNI changes must be checked locally. UI tests replace the platform with `FakeBackend`; `PlatformTest` covers only platform decisions that need no native library, so services, NSD and JNI calls need a device check.

## Architecture

```text
stock adb -> loopback bridge -> relay <- device agent (Android foreground service) -> local adbd
```

Both endpoints dial out to the relay. The unit of forwarding is a TCP connection carrying opaque bytes, never an ADB command.

### Two TLS layers

Every forwarded stream has two independent mutual TLS 1.3 layers, both built on `Endpoint`/`Channel` in `crates/transport` with exact SPKI pinning:

- **Outer (membership):** bridge or device to relay. The relay allowlists peers from the SQLite registry.
- **Inner (end-to-end):** bridge is the client, device is the server. The relay only sees its ciphertext.

A device therefore has two identities, membership and inner. Its inner SPKI is stored in the registry at enrollment so that a bridge can look it up through the relay.

Four decisions are deliberately separate, and passing one never implies another: relay membership, peer authentication, phone-owner approval, native ADB authorization (`docs/security.md`).

### Life of a stream

1. The device agent holds a control connection to the relay, sending a one-byte heartbeat every 30 s; the relay drops it after 90 s without one.
2. `adb` connects to the bridge's persistent loopback port. The bridge opens a relay connection and sends a 42-byte `WireRequest` header (`crates/route`: 1 bridge route, 2 device route, 3 device control, 4 inner-SPKI lookup).
3. The relay checks the verified pin against `Membership`, then notifies the device over control with the stream ID and the bridge's membership SPKI.
4. The device runs its `HostAuthorizer`, opens a separate data connection, and the relay pairs the two legs by device and stream ID.
5. The device obtains a freshly validated local adbd socket from its `LocalProvider`, and bytes are copied both ways.

Changes to the wire header, control notification or heartbeat affect `route`, `relay`, `device` and `bridge` together. The full-stack host tests are in `crates/device/tests/runtime.rs` and `crates/bridge/tests/runtime.rs`.

### Linux side

`crates/cli` is the single binary for all roles. `crates/server` hosts the private Unix admin socket and optionally starts the relay and the TLS enrollment listener (`crates/enroll`, certificates from `crates/pki`) in the same process. The relay polls the registry revision to close routes of revoked members. Management is only ever through the local socket or direct registry access, never a TCP port.

### Android side

- **Rust (`crates/android`)** is the JNI library. It wraps the platform-independent `DeviceRuntime` from `crates/device`, and owns enrollment, approval state and the paired-host trust store (`hosts.rs`). Rust cannot open arbitrary targets: it calls back into Java for connected socket fds, for both the local adbd and relay legs.
- **Java platform code** owns the foreground service, NSD discovery, local endpoint revalidation and network selection. `DeviceNetworks`/`LocalDebuggingConnector` keep local ADB on Wi-Fi while relay traffic may use cellular, without changing the process default network.
- **Java UI:** `AppModel` holds all state and decisions, `ScreenRenderer` only renders, `MainActivity` wires input and dialogs. The agent outlives the activity, so `AppModel` polls snapshots instead of owning agent state. The UI must not see ADB bytes.

Adding a platform call means extending `Backend`, `AndroidBackend` and the test `FakeBackend`, and for native calls adding a `static native` method in `NativeCore.java` with a matching `Java_dev_adbwire_adbwire_NativeCore_*` export. Enum ordinals in `Models.java` are JNI values.

`crates/protocol` (session gate) is used only by the in-app offline approval rehearsal (`demo.rs`). It does not enforce live sessions; live approval is in `crates/android/src/device.rs`.

## Operational behavior worth knowing

- One `adbwire bridge` process serves one device. Each device needs its own profile and loopback port, and nothing restarts a bridge that exits.
- The stock ADB server reconnects to the loopback port by itself after a drop. Under the default "Ask every time" policy each reconnect opens a new stream and prompts again on the phone, so recurring approval prompts are expected.
- If `adb connect` says `already connected` but the device is `offline`, run `adb disconnect` first, then connect.
- Installing the app with `adb install` through adbwire itself fails midway, because replacing the APK kills the agent carrying the connection. Use the in-app updater or a direct ADB connection.
- After replacing the APK, the device agent may need to be started again on the phone.

## Documentation

- **The repository is public, and its history has already been rewritten once to remove private details.** In docs, commits and release notes, use placeholders for device models, device IDs, key fingerprints, real IPs, hostnames, server paths and personal apps. `.tools/` is ignored and holds live keys, profiles and logs: never commit or quote its contents.
- `docs/decisions/README.md` is the decision log (D001 onwards). Append a row for architectural decisions.
- `README.md` mixes design targets with shipped behavior: QUIC, shared mode, takeover and session deadlines are targets, not code.
- Several docs lag behind the code (for example, `docs/device.md` describes an older control notification and says there are no retries, and `docs/status.md` is a dated handoff). Check the source before relying on them.
- `docs/android.md` records physical-device evidence, including what was not verified.

## Releases

Increase both `versionCode` and `versionName` in `app/android/app/build.gradle`; the in-app updater needs both. The updater also relies on the tag format, exact APK asset names and a matching `SHA256SUMS` entry described in `docs/development.md`.

A release is a GitHub prerelease `vX.Y.Z-dev` on `main` with `adbwire-android-arm64-debug.apk`, `adbwire-linux-x86_64`, `adbwire-linux-aarch64` (static musl) and `SHA256SUMS`. Pass the branch name to `gh release create --target`; a commit SHA has been rejected with HTTP 422. `deploy/prepare.sh` and `deploy/zig-cc` build for the native architecture only, so the other Linux binary needs a separate cross-compiler wrapper. Publishing, like pushing, needs the user's request.

# Project status and handoff

Updated: 2026-12-23 07:24 UTC
Branch: `main` at `f39cf28`
Release: `v0.0.1-dev` (debug APK)

## Completed in this phase

### Role-separated Android networking (D030)

- Added Android-side role separation so local Wireless debugging traffic stays on
  Wi-Fi while Relay traffic uses validated cellular when the default Wi-Fi has no
  internet.
- No process-wide default-network change and no cross-network fallback are used.
- Verified on a a physical Android 11 test phone (Android 11 / API 30):
  - Wi-Fi hotspot `192.0.2.0/24` was unvalidated; cellular LTE
    `198.51.100.0/30` was validated.
  - Device agent registered at the public Relay while the Wi-Fi had no internet.
  - In-app approval succeeded and host ADB over Relay returned
    `split-wifi-sim-ok / test phone / 30`.
  - USB was used only for installation/observation; no USB data path,
    `local-adbd-port` file, or `adb tcpip` listener was used.
  - After unplugging USB, a fresh host ADB server connected to the local bridge
    endpoint and returned `no-usb-split-ok / test phone / 30`.
- Recorded in `docs/android.md`.

### VPN/proxy coexistence fix

- With a VPN app active (`tun0`, VPN transport, all app UIDs routed), Android/OEM Android build
  rejected `Network.bindSocket` to the underlying Wi-Fi network with `EPERM`.
  Relay control and Relay data legs worked, but the local ADB leg failed with
  `forward:Local`.
- `DebugEndpoint.kt` now falls back to an unbound socket when the network bind is
  refused, while still revalidating `isLocal()` and binding the source address to
  the validated local interface IP before connecting. Failures remain fail-closed.
- Verified with the VPN active through the public Relay:
  - In-app approval succeeded.
  - Host ADB returned `vpn-relay-ok / test phone / 30`.
  - USB was used only to foreground the app and tap Approve during automation;
    the host data path was the local bridge endpoint.
- Recorded in `docs/android.md` under "VPN and proxy coexistence".

### Release assets

- `v0.0.1-dev` includes:
  - `adbwire-linux-x86_64`
  - `adbwire-linux-aarch64`
  - `adbwire-android-arm64-debug.apk`
  - `SHA256SUMS`
- Android APK SHA256:
  `165af648dc411018fc2444574a15c162f33cbb10941eeaa4a2f5d780da258a6c`
- Checks passed: `scripts/check-all.sh`.


## Known limitations and next steps

- `adb connect` retry storms can create many pending Relay legs. Approve promptly,
  or coalesce/limit pending legs per device on the device/Relay side.
- Network changes or VPN restarts can leave the device-agent control socket stale.
  Stop and Start the device agent after changing networks until automatic
  reconnection is implemented.
- The APK is still debug-signed. Production signing, PKI issuance/rotation, and
  release publishing remain open.
- Other pending product work: persistent host approval allowlists, relay/agent
  status UI, foreground-service resilience, OEM Android build Wireless-debugging-toggle
  prompt, cleanup of old registry entries, and promoting the ARM64 musl
  cross-build recipe into `deploy/`.
- Untested evidence gates: other vendors/Android versions, cellular-only,
  IPv6/QUIC, long background/Doze, and broad NAT traversal.
- Keep the host-test vs Android-shell evidence distinction in future reports.

## Useful entry points

- Android networking notes: `docs/android.md`
- Decisions: `docs/decisions/README.md` (especially D030)
- Checks: `scripts/check-all.sh`, `scripts/check-app.sh`
- Android build: `scripts/build-debug.sh` (rebuilds JNI first)
- Repository rules: `AGENTS.md`

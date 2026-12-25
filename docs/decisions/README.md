# Architecture decision record: initial scope

Accepted decisions describe the target, not shipped features. D003, D024 and the Pigeon part of D025 are superseded.

| ID | Decision | Reason |
| --- | --- | --- |
| D001 | adbwire | Describe a transparent wire for stock ADB. |
| D002 | English repository | Keep code, docs and UI consistent. |
| D003 | Rust and Java UI (superseded by D024) | Original Android split. |
| D004 | Prefer QUIC | Allow migration and independent streams. |
| D005 | Outbound Android connections | Avoid inbound phone listeners for the relay. |
| D006 | Wireless and USB-initialized TCP debugging | Separate Wi-Fi and conditional cellular use. |
| D007 | Docker Compose | Self-host the relay. |
| D008 | One Linux binary with server and bridge roles | Support separate and colocated deployments. |
| D009 | IPv4 and IPv6 | Allow different address families on each leg. |
| D010 | Transparent byte streams | Preserve stock ADB tools. |
| D011 | Relay first | Defer direct paths until measured. |
| D012 | Independent keys and one-time QR enrollment | Revoke one device at a time. |
| D013 | On Demand and Always Online | Separate availability from access. |
| D014 | Persistent ports, aliases, wrapper and JSON | Stable automation. |
| D015 | Prefer temporary native pairing relay | Preserve Android authorization and local fallback. |
| D016 | NSD, validated cache and manual local port | Handle changing ports and discovery failures. |
| D017 | Mutual end-to-end TLS 1.3 | Keep payloads opaque to the relay. |
| D018 | Authenticated TCP fallback | Support networks without UDP. |
| D019 | Level 2 recovery | Restore ADB availability without command replay. |
| D020 | Per-host authorization | Pairing is not ongoing consent. |
| D021 | Exclusive by default | Reduce conflicting actions. |
| D022 | CLI over local Unix socket | No public management listener. |
| D023 | Minimal home and detailed diagnostics | Keep session controls visible. |
| D024 | Flutter/Dart UI and Rust core (UI superseded by D037) | Separate presentation and transport. |
| D025 | Kotlin service, JNI and Pigeon (Pigeon superseded by D037, Kotlin by D038) | Keep the runtime independent of UI lifetime. |
| D026 | Android 11 minimum | Native wireless debugging baseline. |
| D027 | MIT OR Apache-2.0 | Dual licensing. |
| D028 | Risk-driven delivery | Validate phone constraints before relay investment. |
| D029 | Linux node IDs use SHA-256 over raw Ed25519 public keys | Keep identity independent of certificate lifetimes. Provision each role explicitly; a node ID does not confer authority. |
| D030 | Role-separated Android network binding | Keep local Wireless debugging on Wi-Fi while relay traffic uses validated cellular data when Wi-Fi has no internet; no process-wide network change and no fallback across networks. |
| D031 | GitHub Releases for Android self-updates | Reuse tagged releases without a separate update server. Require a compatible ARM64 APK with a GitHub SHA-256 digest and release `SHA256SUMS`, fail closed on missing or mismatched metadata, download only from GitHub HTTPS hosts, and always hand installation to Android's PackageInstaller with explicit user confirmation. |
| D032 | Persist device inner SPKI for bridge configuration | Registration already receives the device inner CSR, so store the issued inner SPKI beside the membership pin and serve it only to authenticated bridge members through the relay. This removes the USB file read from host setup while preserving pinned end-to-end TLS and failing closed for legacy enrollments without a stored pin. |
| D033 | CLI-assisted TCP mode switch | Automate the debug-app `local-adbd-port` persistence and stock `adb tcpip` sequence in `adbwire tcpip` by invoking only stock `adb`, verifying the app-private write before restarting adbd, reconnecting the loopback endpoint with a bounded wait and verifying `service.adb.tcp.port`. Never implement ADB commands in adbwire; keep the ordinary-app/debug-only boundary and document the exposed plain-TCP adbd listener. |
| D034 | Screen-off resilient device agent | Keep the user-started foreground device agent online across screen sleep and transient network loss with capped exponential backoff and jitter, a partial wake lock and a Wi-Fi lock, release all resources on Stop, report explicit connecting/connected/reconnecting/stopped/failed control states to Settings and the notification, and fail closed on non-recoverable authentication or authorization errors. | A dropped control socket with no reconnect left the phone offline until the user manually restarted the agent, while the UI could show Running from a cached boolean. |
| D035 | Device control heartbeat | Send a one-byte device-to-relay control heartbeat every 30 seconds; the relay accepts valid heartbeat bytes, closes a control connection after 90 seconds without a heartbeat from registration, and still closes on invalid bytes. Keep long proxy timeouts as deployment safety while heartbeats keep NAT and proxy state alive. | Idle control connections were silently cut by proxy timeouts, leaving the phone locally Connected while the relay had already dropped its control entry. |
| D036 | Android paired-host trust policy | Treat the enrolled bridge SPKI in `device-agent.json` as the phone's paired host; expose it on Devices with its SPKI SHA-256 fingerprint, full key and persistent policy. Deny any non-matching relay-forwarded pin without prompting. Keep Ask every time as the default, scope Allow while running to the current runtime and clear it on stop/failure, make Block persist and cancel pending requests, store records atomically in private mode 0600 JSON and fail closed on corrupt or unsafe storage. | The Devices tab was a placeholder and repeated host approvals had no visible paired record, local policy or revocation control. |
| D037 | Java and Android Views UI | Supersedes the Flutter UI of D024 and the Pigeon channels of D025. The app only targets Android, so a cross-platform toolkit added a second runtime and a generated bridge without a benefit. State and decisions live in `AppModel`, which reaches the platform only through the `Backend` interface so host tests can replace it. The Kotlin service and network code stays and may move to Java later. The package name, signing key, private files and JNI contract are unchanged, so existing enrollments survive an update. QR scanning uses ZXing. |
| D038 | No Kotlin in the Android app | Completes D037. The service, network and update code is Java and the Gradle scripts are Groovy, so the app has one language besides Rust and no Kotlin compiler. JNI names, callbacks, private files and notification channels are unchanged. AndroidX and Material still bring the Kotlin standard library as a transitive dependency. |
| D039 | Close routes to silent devices | The relay closes an active route after 90 seconds with neither a device control heartbeat nor bytes from the device on that route. The bridge enables TCP keepalive and a 60-second user timeout on its relay connections. ADB's own keepalive ends at the loopback bridge, and a proxy in front of the relay can hold a vanished device's connection open, so stock ADB kept listing the device as `device`. The wire format is unchanged. A healthy but idle stream is also closed if the control connection stays down that long. |

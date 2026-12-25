# adbwire

A private relay for stock Android Debug Bridge connections across networks.

Status: early feasibility work. The ARM64 diagnostic calls the Rust endpoint candidate filter via Kotlin and JNI. The Flutter diagnostic under `app/` counts advertisements and checks resolved addresses against local interfaces. [API 30 device results](docs/android.md) cover discovery, local address matching and one successful local TCP connection from the ordinary app, not ADB authentication or pairing. The [authenticated transport](docs/transport.md) forwards opaque TLS 1.3 bytes over host-tested local streams and can allowlist several pinned server members. The [route skeleton](docs/route.md) pairs stream requests and admits verified member pins. A [loopback-only relay skeleton](docs/relay.md) combines member authentication, route admission and opaque forwarding in host tests. A [membership registry](docs/registry.md) stores members and single-use invitations in private SQLite, with local `adbwire registry` and private admin-socket `adbwire admin invite|list|revoke` commands. The loopback relay reads that registry and closes routes of revoked members; `adbwire server --relay-bind 127.0.0.1:PORT` can start it with explicit development certificate files. A bridge store persists device aliases and stable loopback ports with conflict refusal, a host-tested bridge runtime forwards local loopback connections over the authenticated relay and end-to-end TLS, a device runtime handles authenticated control notifications and per-stream local ADB byte forwarding, `adbwire bridge` runs the loopback bridge, and `adbwire pki`/`device-config`/`device-enroll`/`device-bootstrap` create development certificates, enroll a device through the private admin socket or server-authenticated TLS enrollment listener and write Android configuration. No public relay/bridge network listener or authenticated ADB yet.

[Architecture](docs/architecture.md) · [Transport](docs/transport.md) · [Route](docs/route.md) · [Relay](docs/relay.md) · [Registry](docs/registry.md) · [Bridge](docs/bridge.md) · [PKI](docs/pki.md) · [Protocol model](docs/protocol.md) · [Security](docs/security.md) · [Decisions](docs/decisions/README.md) · [Roadmap](docs/roadmap.md) · [Development](docs/development.md) · [Android feasibility](docs/android.md)

## Linux CLI (available now)

Build the local tools and validate the [server](crates/config/examples/server.toml) and [bridge](crates/config/examples/bridge.toml) templates:

~~~sh
cargo build --locked -p adbwire
target/debug/adbwire config check crates/config/examples/server.toml --role server
target/debug/adbwire config example bridge | target/debug/adbwire config check - --json
~~~

See [configuration v1](docs/configuration.md) for fields, defaults and exit codes. These commands operate offline.

The [local management service](docs/server.md) supports `adbwire server` and `adbwire admin status` over a private Unix socket. No TCP or UDP listeners are started. Relay traffic, the bridge, device commands and other administration operations below are design targets.

Use `adbwire identity init` and `adbwire identity show` for [local Linux identity provisioning](docs/identity.md). This does not enroll or authenticate a peer.

For a network-isolated Podman deployment, follow the [container guide](deploy/README.md).

## Deployment and addressing

Ship one Linux binary with two roles: `adbwire server` and `adbwire bridge`. Run the bridge alongside the server on a trusted VPS or on a separate Linux workstation. In both deployments, only the bridge exposes a loopback listener for stock ADB. The server targets OCI containers on Podman or Docker.

Support IPv4-only, IPv6-only, and dual-stack relay access. Accept DNS names, IPv4 literals, and bracketed IPv6 endpoints such as `[2001:db8::1]:443`. Resolve A and AAAA records and fall back between available addresses. Test UDP and TCP over both address families through Podman and Docker, including an IPv6-only phone and an IPv4-only bridge using the same dual-stack relay. Relay addressing is independent of local ADB addressing.

## Server administration

Version 0.1 targets `adbwire admin` as the management client. It talks to the running server through a structured local API on a Unix domain socket, not by editing the database. Restrict socket access to authorized local administrators. Keep the socket inside the container. Use `podman compose exec adbwire adbwire admin status` or the equivalent Docker Compose command. Do not expose a management TCP port.

Support device and session listings, single-use invitations, registration revocation, and relay session termination. Provide `--json` for automation. Server administrators cannot grant Android session approval. A web dashboard is deferred.

## Multi-device CLI

The bridge persists a loopback port per stable device identity, independent of its editable, unique local alias. Allocate an available port on first use or accept `--port`. Report conflicts without silently changing the endpoint. Never route a stale mapping to a different device.

- `adbwire devices --json` lists devices and their connection states for scripts.
- `adbwire endpoint phone` prints the connected device's endpoint or exits with an error.
- `adbwire adb phone shell` invokes stock `adb -s <endpoint> shell` without shell interpolation. Preserve standard streams, binary output, and the child exit status. Send diagnostics to stderr.
- `adbwire tcpip --data-dir DIR [--port 5555] phone2` switches an online wireless-connected device to USB-initialized TCP debugging through stock `adb`: it persists the app-private `local-adbd-port`, runs `adb tcpip PORT`, reconnects the loopback endpoint and verifies `service.adb.tcp.port`. It requires a debuggable development app (`run-as`); the plain-TCP adbd listener remains exposed on the phone network until `adb usb` or reboot.

## Android support

The minimum supported version is Android 11 (API 30, `minSdk = 30`) for both debugging modes. Android 10 and earlier are out of scope. Test the minimum supported version on a physical device as well as newer Android releases with stricter foreground service requirements.

## Android UI

Use Flutter and Dart with Material 3, English UI strings, and light, dark, and system themes. Keep Home focused on relay status, local debugging availability, active hosts, and immediate disconnect. Distinguish an idle online relay from an active ADB session. Use Devices for host trust and authorization, Settings for configuration, and a separate Diagnostics screen for transport, latency, traffic, discovery, and encryption details.

## Android service ownership

The Kotlin foreground service owns a single Rust core and its Tokio runtime via JNI. Flutter uses typed Pigeon platform channels for commands, state snapshots, and events. Kotlin handles Android lifecycle and platform APIs; Rust handles transport and sessions. ADB payloads never cross into Dart.

Detaching the Flutter engine does not stop the service. When the UI returns, bind to the existing service and synchronize current state without starting a second runtime or relay connection. Explicit Stop releases the core. Android may still terminate the service process.

## Android lifecycle

Default to On Demand. Users can enable Always Online to keep a control connection open through a visible foreground service, subject to Android background limits. The user-started agent relinks after transient control or network losses with capped exponential backoff and jitter, and sends a one-byte control-channel heartbeat every 30 seconds so NAT and proxy idle timers do not silently drop the relay channel. The relay only enforces its 90-second heartbeat cutoff after a connection has sent at least one heartbeat, keeping rolling upgrades compatible with older agents. While it runs, the foreground service holds a partial wake lock and a Wi-Fi lock so screen sleep does not suspend the connection. The Settings status and foreground notification distinguish connecting, connected, reconnecting, stopped and failed states instead of showing only whether a thread exists. Explicit Stop releases the runtime and both locks, and recognized permanent authentication or authorization failures stop reconnection. Being online does not grant ADB access. Open a data stream only for an authorized session. When the session ends, close the data stream and return to idle in Always Online mode or disconnect in On Demand mode. An explicit Stop action ends all sessions and disables reconnection until the user starts the service again.

## End-to-end encryption

Regardless of the transport on either relay leg, inside each forwarded bidirectional stream, establish a separate mutually authenticated TLS 1.3 session between the Linux bridge and Android using rustls. Verify the peer against the identity approved during pairing, independently of relay enrollment. Require this for both pairing and debugging traffic in all deployments. Fail closed on authentication errors; never fall back to plaintext or relay-only encryption.

The relay sees routing metadata, timing, and traffic volume, but not the forwarded payload. A compromised bridge host can still access plaintext, including when it shares a VPS with the relay.

## Device identity and pairing

Each endpoint generates its own key pair locally. A short-lived, single-use QR invitation carries the relay address, relay identity fingerprint, and enrollment credential, never a long-term private key. Relay enrollment alone does not authorize phone access.

The user verifies the peer identity on both endpoints and explicitly approves the Linux host on Android. The phone stores the trusted host identity and allows revocation. Keep native Android ADB pairing and authorization separate and intact.

## Per-host session authorization

Android owns the policy for each verified host identity, not its alias. Pairing alone never grants a session. Default to `ask` for every new session. The phone owner may select `allow_until` (a fixed deadline), `allow_while_running` (the current user-started service run only), or `blocked`. Neither the relay nor the bridge can change policy.

Configure a maximum session duration and reconnect grace period per host. Recovery cannot extend the original session deadline. End access at the earliest applicable deadline, explicit disconnect, block, or revocation. Explain that approval grants full native ADB capabilities, keep the active host visible, and offer immediate disconnect and revocation.

## Concurrent host access

Android enforces exclusive access by default: one active bridge identity per phone, not one command per host. Other hosts receive a busy response. A takeover requires explicit approval on the phone, even for a preauthorized host. On approval, terminate the previous session and cancel its recovery before granting the new session. Rejection leaves the current session intact.

The phone owner may enable shared mode and set a maximum number of active hosts. Apply authorization, expiry, and disconnect independently to each host. Validate concurrent adbd connections on target devices. These controls cover adbwire sessions only, not direct ADB access or competing processes on a single host.

## Native ADB pairing

Reuse existing ADB authorization first. For a new host, prefer a temporary relay to the native pairing service after the user opens Android's pairing screen and approves the session. Use a separate ephemeral loopback port and stock `adb pair`. Never log or persist the pairing code. Close the temporary route on completion, cancellation, or timeout.

If remote pairing is unavailable, support direct LAN pairing. USB initialization is a separate fallback for TCP debugging, not a substitute for wireless TLS pairing. Remote pairing still requires on-device validation.

## Transport scope

Version 0.1 uses the VPS relay exclusively, even on a shared LAN. Keep route selection separate from ADB forwarding: the forwarding layer consumes a bidirectional byte stream without knowing how it was established. A future direct transport must preserve peer authentication and session authorization. Direct discovery and NAT traversal are out of scope for 0.1.

### Transport selection (v0.1)

Each endpoint independently prefers QUIC (UDP/443) and automatically retries over TCP with TLS (TCP/443) on network failures such as a UDP timeout. Support mixed transports in either direction. Never trigger fallback on certificate errors, identity mismatches, authorization failures, or revocation. Apply the same relay authentication and end-to-end TLS requirements on both transports.

QUIC uses a control stream and one bidirectional stream per forwarded connection. TCP uses a persistent TLS control connection and a separate TLS connection per authorized data stream. Fallback establishes a new connection; it does not transparently resume an interrupted ADB stream.

## Connection recovery (v0.1: Level 2)

Prefer native QUIC migration when available. If the connection breaks, report interrupted operations to the caller. Never replay ADB commands. Retry with capped exponential backoff and jitter; pause while offline and retry when connectivity returns.

For a previously connected device, reauthenticate the peer, check that session authorization remains valid, and revalidate or rediscover the local adbd endpoint. Reconnect stock ADB on the same loopback port and report readiness only after ADB confirms the device is online. If approval has expired or native authorization is missing, wait for user action. Explicit disconnect or revocation cancels pending recovery.

Keep recovery separate from byte forwarding. Transparent stream resumption (Level 3) is deferred; interrupted shells, transfers, and scrcpy sessions may need to be restarted.

## Proposed architecture

```text
Linux                                         Android
adb -> loopback bridge -> VPS relay <- foreground app -> local adbd
```

Both endpoints initiate outbound connections to the relay. Forward connections, not individual ADB commands. The containerized relay routes authenticated sessions without terminating the end-to-end device connection. Never publish an ADB listener on the VPS.

- Android: Flutter/Dart UI, Android foreground service, and Rust networking core. Keep the connection lifecycle independent of the Flutter screen lifecycle.
- Linux: a Rust bridge bound to loopback only. Keep pairing and debugging as separate endpoints. Use stock `adb pair` and `adb connect`.
- Relay: authenticate both peers, enforce session expiry, and forward opaque bytes. No arbitrary forwarding destinations or payload logging.

## Android connection modes

- Native wireless debugging (Android 11+): discover separate pairing and connection ports. Start here.
- USB-initialized TCP debugging: target cellular-only operation where supported. Verify listener exposure, authorization, and reboot behavior on each supported device. The relay does not protect a directly reachable adbd listener.

## Local endpoint discovery

Use Android NSD for `_adb-tls-connect._tcp` and `_adb-tls-pairing._tcp`. Treat results as candidates, not proof of identity. Accept only endpoints on the phone itself. Never select another LAN device or infer identity from an open port. Cache only the last validated debugging endpoint as a hint; revalidate before use and invalidate on network changes or connection failure. Never cache pairing endpoints. If discovery fails or is ambiguous, let the user enter the local port shown by Android, not an arbitrary host.

## First feasibility test

On an unrooted Android 11 device, verify that an ordinary app can discover and reach its own wireless debugging pairing and connection ports. Test port changes, Wi-Fi changes, and loss of Wi-Fi separately. Relay reachability does not imply that Android keeps adbd available.

## Trust boundary

A transparent tunnel cannot enforce read-only ADB access. Only connect a trusted host. Keep user approval, visible session state, and revocation on the phone.

## License

Licensed under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option.

SPDX-License-Identifier: MIT OR Apache-2.0

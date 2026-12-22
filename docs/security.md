# Security boundaries

This is a development project. Do not use the diagnostics or offline tests as evidence that remote access is safe or operational.

## Separate decisions

1. **Relay membership:** may a node use relay resources? An enrollment invitation is not a phone access grant.
2. **Peer authentication:** is this the independently verified peer? A relay-supplied identifier, alias, or valid but unrelated certificate is insufficient.
3. **Phone authorization:** does the owner permit this host, purpose and time window? The phone must display the active host and offer immediate disconnect and revocation.
4. **Native ADB authorization:** does Android itself accept the stock ADB client? adbwire must not replace this decision.

A transparent connection can grant full native ADB capabilities. It cannot enforce read-only commands. A compromised approved workstation or another process able to use its loopback port is a risk. Direct adbd exposure is outside the tunnel's protections.

## Failure handling

- Require independent end-to-end mutual TLS 1.3 for pairing and debugging. A relay can observe routing metadata and disrupt service. Do not trust it with payloads or session approval.
- Only transport failures may cause transport fallback. Certificate, identity, authorization and revocation failures must not trigger fallback or recovery. Never downgrade to plaintext.
- Treat a lost prompt, stale callback, expired deadline or missing approval as no permission. Stop must disable reconnection. Never replay interrupted commands.
- Protect key directories and backups; never log credentials, pairing codes, private keys or ADB payloads. See [Linux key storage](identity.md).
- Keep the local management socket private. Its health response is not authorization evidence.

## Current limits

The [session gate](protocol.md) is a local decision model, not an enforcement point in the running app. Its caller is responsible for verified identity, trusted local events, accurate elapsed time, durable revocation and stream closure. The [authenticated transport](transport.md) is a host-tested TLS 1.3 byte-stream primitive using test credentials. It is not a listener or enforcement service. The [route skeleton](route.md) forwards opaque bytes after a routing header, and the [loopback relay](relay.md) now authenticates bridge and device members, admits their route requests and forwards opaque bytes between them in host tests. These use disposable test certificates and local test streams, not a production trust store or public listener. The [membership registry](registry.md) stores active and revoked member pins with single-use hashed invitations in private SQLite storage; revocation updates the next generated allowlist. The loopback relay reads the registry per connection and polls revocation to close pending and active routes. `adbwire server` can start it only with an explicit loopback bind and caller-supplied development certificate files. Registry management is available both through direct local CLI access under owner-only storage permissions and through the owner-only Unix admin socket of `adbwire server`; no TCP admin port exists. Bridge mappings keep stable loopback ports and permissions in private SQLite; the bridge runtime forwards local loopback connections over membership TLS and an independent end-to-end TLS stream with a bounded handshake timeout. The development CA stores its unencrypted key in an owner-only local directory and issues certificates for existing identity keys; it is not production PKI. Host authorization requires a per-stream callback in DeviceRuntime; the Android service presents the bridge SPKI via notification with explicit Approve/Deny and denies on timeout. Physical API 30 testing confirmed the full fingerprint notification and Approve path allowing a stock ADB shell round trip; physical Deny/timeout button automation remains unconfirmed.

A debug APK completed one stock ADB shell round trip on an API 30 device through the local loopback relay/bridge/device stack, and a subsequent LAN-hosted simulated VPS relay test completed a stock ADB round trip with separate Android and Linux bridge connections to the non-loopback listener using explicit `--relay-allow-public` and development certificates. Revocation made both test transports offline. Internet traversal, production enrollment, other devices, IPv6/QUIC and cellular operation remain unverified. The device runtime keeps a separate authenticated control channel and opens per-stream data connections. Android provides a per-stream connector callback that must revalidate the local debugging endpoint; Rust exposes no arbitrary host/port API and closes a stream on a negative or failed connector result. Enrollment transport, certificate issuance, live session controls, public relay/bridge networking and the Android data path remain unimplemented.

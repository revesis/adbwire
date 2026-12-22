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

The [session gate](protocol.md) is a local decision model, not an enforcement point in the running app. Its caller is responsible for verified identity, trusted local events, accurate elapsed time, durable revocation and stream closure. The [authenticated transport](transport.md) is a host-tested TLS 1.3 byte-stream primitive using test credentials. It is not a listener or enforcement service. The [route skeleton](route.md) forwards opaque bytes over local test streams after a routing header. Separately tested member admission binds verified transport pins to bridge or device route requests, but the forwarding test does not yet run over membership-authenticated relay legs. The offline TLS labs use a disposable test CA and are not a production trust store. Enrollment, live session controls, relay/bridge networking and the remote data path remain unimplemented.

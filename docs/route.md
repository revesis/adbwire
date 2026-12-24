# Local route skeleton

`adbwire-route` matches a bridge stream request with a device stream request and forwards bytes opaquely between the two legs. It is a host-tested library primitive, not a relay process. It opens no sockets, has no CLI entry, does not read configuration, does not persist routes and does not interpret ADB.

## Request header

Wire messages are fixed 42-byte headers. Kinds 1 and 2 are bridge/device route requests. Kind 3 is an authenticated device control registration containing only the nonzero device identifier and a zero stream field. Kind 4 is an authenticated bridge lookup for a device member's persisted inner server SPKI, also carrying only the device identifier and a zero stream field; `WireRequest` encodes and decodes all four. `Membership::admit_control` permits kind 3 only for the registered device pin, and `Membership::admit_bridge` permits kind 4 only for an active bridge member. The relay replies to kind 4 with a two-byte big-endian length and the SPKI bytes, or a zero length when no inner SPKI is recorded, then closes the connection.

Each leg begins with a fixed 42-byte routing header:

| Bytes | Field |
| ---: | --- |
| 1 | Protocol version, currently 1 |
| 1 | Peer kind: 1 bridge or 2 device |
| 32 | Nonzero device identifier |
| 8 | Nonzero stream identifier, big-endian |

Decoding rejects wrong versions, unknown peer kinds, zero device identifiers and zero stream identifiers. The router requires one bridge request and one device request with identical device and stream identifiers. Duplicate keys and requests beyond the configured route limit are rejected before any byte forwarding starts.

The header is routing metadata, not authentication. **Relay membership authentication and encryption of the relay leg are not implemented.** A production ingress must authenticate and scope the relay membership connection before calling this router. The current tests intentionally model only a local host harness with Unix streams; they are not evidence that a deployed relay leg is protected.

## Membership admission

`Membership` binds verified TLS peer pins to either a bridge or a specific device identifier. It rejects empty or duplicate pins and duplicate device registrations. `Membership::admit` accepts a `RouteRequest` only from the matching authenticated member: a bridge may request bridge routes, while a device may request only routes carrying its registered device identifier. The peer pin must come from a completed transport handshake. `Router::reserve` returns a bounded `RouteLease` for callers that forward already-admitted streams, and async header helpers are available for the [loopback relay](relay.md).

## Forwarding and lifecycle

`Router::pair` splits both caller-supplied duplex streams, validates both headers, reserves the route key, and starts one copy task per direction. Bytes after the headers are never inspected or transformed. Closing one direction propagates a write shutdown to the opposite writer. Normal peer disconnect errors complete a route; an active key is always released when `pair` exits. Callers own I/O timeouts and transport connections.

## Host test evidence

Run `cargo test --locked -p adbwire-route`. Tests use paired local Unix streams and the [authenticated transport](transport.md) as the inner end-to-end TLS 1.3 channel.

- Matching bridge and device requests carry a binary payload and reply in both directions through an inner mutual TLS channel. Relay-side capture contains the route header and TLS records, but not the application marker payload.
- Invalid versions, peer kinds and identifiers are rejected, and both peer streams close without forwarding.
- Swapped roles and mismatched device or stream identifiers are rejected.
- A duplicate active key and a request over the route limit are rejected while the existing route continues.
- Two independently authenticated member channels are admitted with their matched peer pins; spoofed roles, device identifiers and unknown pins are rejected. This admission test reads route headers over authenticated TLS channels, while the separate forwarding test still uses local raw legs around the opaque route.

The `adbwire-relay` loopback host-test ingress now performs membership authentication, admission and full-duplex forwarding. Public listeners, CLI/runtime integration, production credentials, enrollment and Android integration remain unimplemented.

No listener, DNS lookup, external interface, stock ADB, Android device, enrollment or production certificate authority is involved.

# Loopback relay ingress

`adbwire-relay` connects the authenticated transport, route admission and opaque forwarding into a host-testable relay skeleton. `Relay::bind` accepts only loopback addresses. `Relay::bind_public` (enabled by `adbwire server --relay-allow-public`) is the explicit opt-in for a manually exposed/VPS listener. `adbwire server` can start it in-process with explicit loopback, identity, certificate, trust-root and server-name options; those certificate inputs are caller-supplied development material. It has no public listener, enrollment transport, certificate issuance or Android integration.

## Ingress flow

1. A loopback TCP connection completes membership mutual TLS 1.3 through `adbwire-transport` using the [registry](registry.md)'s freshly generated active allowlist for that connection.
2. The relay reads one [route request](route.md) from the authenticated channel and records the verified peer pin.
3. `Membership::admit` checks that the verified pin is a bridge, or a device matching the claimed device identifier.
4. The authenticated channel is split into read and write halves. A matching opposite peer type with the same device and stream identifiers is paired; the same peer type, duplicate active route, invalid request and route limit are rejected.
5. Two asynchronous copy tasks forward remaining bytes opaquely in both directions. A `RouteLease` bounds the active route count and releases the key when forwarding ends.

The relay reads only membership certificates, route headers and opaque bytes. It does not parse ADB or inspect forwarded payload. The host test establishes a second independent TLS 1.3 session between bridge and device over the forwarded payload stream.

A registered device may hold one authenticated control connection. The relay acknowledges it with ten zero bytes and sends each bridge request as an 8-byte stream identifier, a 2-byte big-endian SPKI length and the bridge's verified membership SPKI pin, and rejects duplicate control connections. Bridge route requests notify the matching control subscriber when present; device control registration replays any matching pending bridge requests, and unmatched pending legs expire after 60 seconds. Revocation removes the control entry and closes pending and active routes.

While serving, the relay polls the registry revision. When it changes, pending legs and active routes whose member pin is no longer allowed are closed, and later connections authenticate against the new allowlist. Propagation is polled rather than an instantaneous lockstep barrier; a connection already in its handshake can briefly complete before the next poll removes it.

## Host test evidence

Run `cargo test --locked -p adbwire-relay`. The test binds `127.0.0.1:0` only. It uses test certificates, establishes two membership connections, submits matching bridge and device route requests, then completes an end-to-end mutual TLS 1.3 handshake over the relay and exchanges 32,000 bytes and a 16,000-byte reply. It verifies the matched peer pins at both outer and inner layers.

The device runtime test drives a full local stack: local TCP client, bridge loopback listener, relay control notification and data pairing, device agent, inner TLS 1.3 and a local TCP adbd stand-in.

The second test keeps an inner route open, revokes the device member, observes route closure through the inner TLS channel, revokes the bridge member and observes rejection of a new member handshake.

The registry can be managed through the running `adbwire server` private Unix admin socket, and `adbwire server --relay-bind 127.0.0.1:PORT` starts the loopback relay in the same process and reports its bound address through `admin status`.

No public interface, external network, phone, ADB endpoint, production CA or enrollment credential is involved. Production readiness still requires certificate issuance and enrollment, durable trust and revocation, bounded connection and handshake timeouts, public transport selection (QUIC preferred with authenticated TCP fallback), runtime lifecycle integration and device tests.

Control connections accept a one-byte device-to-relay heartbeat after registration. The first heartbeat opts the connection into a 90-second liveness cutoff; connections that never send heartbeats retain EOF-only closure for rolling compatibility. Other device-to-relay control bytes close the control channel. Heartbeats carry no payload and do not affect route admission.

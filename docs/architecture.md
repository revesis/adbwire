# Architecture

adbwire aims to connect stock ADB tools to an authorized Android device. It does not interpret ADB commands. The diagram is a target, **not a working tunnel**.

~~~text
Linux                                              Android
stock adb -> loopback bridge                   phone agent -> local adbd
                        \                       /
                         outbound -> relay <- outbound
                        |<-- independent mTLS -->|
~~~

## Authority by component

- **Bridge:** map an approved device to a stable loopback port. Authenticate the phone independently of its relay registration. Never silently reassign a stale device port.
- **Relay:** admit registered nodes and route encrypted streams. Bound resource use. Relay membership, server administration and transport connectivity convey no right to use a phone.
- **Android:** own verified host trust, prompts, session deadlines and stop controls. Recheck that the selected endpoint is local and current. Never accept a remote host or port as a forwarding target.
- **Stock ADB:** retain native pairing and authorization. Unavailable native authorization is not a reason to bypass it.

## Implementation boundaries

| Component | Evidence | Not established |
| --- | --- | --- |
| Linux CLI and server | [Configuration](configuration.md), [local management](server.md), SQLite and [Podman](../deploy/README.md) | Relay listener or bridge process |
| Identity | [Linux provisioning and offline TLS tests](identity.md) | Distributed trust or production authentication |
| Transport | [Authenticated TLS 1.3 local byte channels and server member allowlists](transport.md) | Listeners, production certificates, enrollment, QUIC/TCP fallback or runtime integration |
| Route | [Bounded local stream pairing, opaque forwarding and member admission](route.md) | Network runtime integration |
| Registry | [Persistent member records, one-time invitations, revocation allowlists, local CLI and private admin socket operations](registry.md) | Enrollment transport or certificate issuance |
| Bridge | [Persistent port mappings, loopback listener and outbound authenticated relay forwarding](bridge.md) | Bridge CLI/config runtime, stock ADB integration or Android device |
| PKI | [Local development CA, certificate issuance and device-config generation](pki.md) | Production enrollment protocol, CA protection or rotation |
| Device | [Outbound control/data runtime, end-to-end TLS and local ADB byte forwarding](device.md) | Foreground service/UI, Android endpoint validation implementation, pairing or production enrollment |
| Relay ingress | [Loopback registry-backed member authentication, admission, revocation and opaque forwarding](relay.md), started by `adbwire server` | Public listener, enrollment transport, production certificates or Android runtime |
| Protocol | [Pure Rust control checks and exclusive gate](protocol.md), [on-device approval rehearsal](android.md#physical-rehearsal-regression-api-30-arm64) | Network codec, durable trust or live session enforcement |
| Android | [Discovery and one local TCP connect on API 30](android.md) | Authenticated ADB session, pairing, long-lived forwarding or session enforcement |

The Android target keeps UI in Java, platform lifecycle in Kotlin and authorization in Rust. The UI exchanges local commands and snapshots with the platform code, not ADB bytes. Neither the existing diagnostic timer nor the local server health socket is a session controller.

See [security boundaries](security.md), [decisions](decisions/README.md) and the [roadmap](roadmap.md).

# Device agent runtime

`adbwire-device` is a host-testable outbound device runtime. It connects to the relay as a registered device member, holds an authenticated control channel and opens one authenticated data connection per notified stream. It does not access Android APIs, discover endpoints or interpret ADB; the Android platform adapter must revalidate the local adbd endpoint before passing it to this runtime.

## Local endpoint provider

Before opening the inner TLS data stream, DeviceRuntime calls a platform-provided `HostAuthorizer` with the bridge SPKI pin forwarded by the relay. The default authorizer denies; tests opt in explicitly. The Android adapter maps this to a visible approval notification showing the complete SPKI hex with explicit Approve/Deny actions and a 30-second timeout. Denial or timeout closes the route without forwarding ADB bytes.

The runtime calls a platform-provided `LocalProvider` for every stream. The provider must perform fresh local endpoint validation and return a newly connected local socket. The host runtime exposes `new_with_provider`; the default convenience constructor uses a fixed address for tests. The Android adapter exposes `LocalAdbConnector.openLocalAdb(): Int`, which must revalidate a local debugging endpoint and transfer ownership of a connected socket fd (or -1). Rust accepts no arbitrary host/port API for Android and calls the connector for each stream.

## Control and data flow

1. The runtime connects outbound to the relay, completes device membership TLS 1.3 and sends an authenticated `Control(device_id)` request.
2. The relay accepts the control only when the verified peer pin is registered as that device, acknowledges with an 8-byte zero word and keeps the channel open.
3. When a bridge route request arrives for the device, the relay sends the 8-byte big-endian stream identifier over the control channel.
4. The device opens a separate outbound membership connection, sends a device route request for that stream and completes the independent bridge-to-device end-to-end TLS 1.3 session as the server endpoint.
5. It connects to the caller-supplied local ADB endpoint and copies bytes transparently in both directions. Handshakes are bounded by a configurable timeout (5 seconds by default).

The runtime does not log payloads or implement retries. A control channel failure ends the runtime; the caller decides when to reconnect. The shared device data connection limit is relay-side.

Run `cargo test --locked -p adbwire-device`. The host test starts a loopback relay, bridge runtime, device runtime and an in-process TCP adbd echo stand-in, verifies control registration, then sends two loopback local connections through bridge, relay, device control/data connections and end-to-end TLS. No public network, phone, real adbd or Android API is involved.

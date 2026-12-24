# Bridge local endpoint mappings

`adbwire-bridge` persists a loopback port per device identity and opens the corresponding local TCP endpoint. It does not connect to a relay, authenticate a device, interpret ADB or modify Android authorization.

- `BridgeStore::open(data_dir)` requires an owner-only 0700 directory and creates `bridge.db` as an owner-only 0600 single regular file with SQLite `NOFOLLOW`.
- Each mapping stores a 32-byte device identifier, a unique 1–64 character printable alias and a unique port from 1 through 65535.
- `BridgeStore::endpoint` reuses an existing device's persisted port, fails with `PortInUse` if that loopback port is occupied, and never silently assigns another port. For a new device it tries the requested port or scans upward from `first_port` while skipping assigned and occupied ports.
- Alias conflicts, explicitly requested ports already assigned to another device, non-loopback bind addresses, invalid aliases and invalid ports are rejected before creating a mapping. `rename` preserves the port while enforcing unique aliases.
- `BridgeEndpoint` holds the bound loopback `TcpListener` and exposes its mapping, local address and listener for a future bridge runtime.

The CLI exposes the persisted mapping without opening a new listener:

~~~sh
adbwire devices --data-dir DIR --json
adbwire endpoint --data-dir DIR ALIAS --json
adbwire adb --data-dir DIR ALIAS shell getprop ro.product.model
~~~

`devices` and `endpoint` validate that the optional `--bind` override is loopback (default `127.0.0.1`). `adb` invokes stock `adb -s <loopback-endpoint> ...` with inherited standard streams, no shell interpolation, and returns the child's exit code. It does not implement ADB itself.

`BridgeRuntime::from_endpoint` takes a bound `BridgeEndpoint`, relay address, outer membership client endpoint and inner end-to-end client endpoint. Each accepted local connection gets the next nonzero stream identifier, connects outbound to the relay over membership TLS, sends a bridge route request, completes end-to-end TLS to the device, then copies bytes transparently in both directions with `copy_bidirectional`. Handshake work is bounded by a configurable timeout (5 seconds by default); failures close the local connection. ADB bytes are never interpreted and never cross into a control channel.

The CLI runs a bridge endpoint with explicit development inputs:

~~~sh
adbwire bridge --config bridge.toml \
  --data-dir DIR --identity-dir DIR \
  --certificate bridge.der --root ca.der \
  --relay-server-name relay.test --relay-pin HEX \
  --device-id HEX64 --device-pin HEX --device-server-name relay.test \
  --alias phone [--port PORT]
~~~

It uses the bridge config's loopback bind and first_port, persists the mapping, resolves the configured relay address once and emits a JSON `bridge_ready` event on stderr before serving local connections. Certificate files and pins are explicit development inputs, not enrollment. The local listener is always loopback.

`device_pin` is optional. When omitted from the CLI/profile, the bridge connects to the relay using its authenticated membership endpoint and sends the kind 4 `WireRequest::DeviceInnerSpki(device_id)` lookup, fetching the inner server SPKI that the server stored during device enrollment. A relay without that record returns a zero length and the bridge exits with `bridge_device_pin`; it never guesses or accepts an unregistered pin. Supplying `device_pin` remains supported for offline tests and pinned profiles.

Use `--profile` (or `-p`) to load the same launch inputs from a JSON file:

~~~sh
adbwire bridge --profile bridge-profile.json
~~~

~~~json
{
  "config": "bridge.toml",
  "data_dir": "bridge-data",
  "identity_dir": "../bridge-identity",
  "certificate": "../bridge.der",
  "root": "../ca.der",
  "relay_server_name": "relay.example.org",
  "relay_pin": "HEX",
  "device_id": "HEX64",
  "device_server_name": "device.public.test",
  "alias": "phone"
}
~~~

Relative paths resolve against the profile file's directory; `alias` defaults to `device`, `port` and `device_pin` are optional. The profile is bounded to 64 KiB and rejects unknown fields. It holds paths and public pin/identifier values only; private keys remain in the identity directory. Do not combine `--profile` with explicit bridge launch flags.

Run `cargo test --locked -p adbwire-bridge`. Host tests verify persistence across reopen, stable port reuse, occupied existing-port refusal without remapping, alias uniqueness and rename, requested-port conflicts, storage permissions and non-loopback rejection. Another test fetches the device inner pin from the loopback relay's registry and verifies that the bridge resolves it before forwarding. A further test runs the bridge against the loopback relay and a device test agent, forwards two local loopback connections over separate routes, completes inner mutual TLS and exchanges binary payloads in both directions. Tests bind only loopback ports and do not touch ADB or a real device.

# Bridge local endpoint mappings

`adbwire-bridge` persists a loopback port per device identity and opens the corresponding local TCP endpoint. It does not connect to a relay, authenticate a device, interpret ADB or modify Android authorization.

- `BridgeStore::open(data_dir)` requires an owner-only 0700 directory and creates `bridge.db` as an owner-only 0600 single regular file with SQLite `NOFOLLOW`.
- Each mapping stores a 32-byte device identifier, a unique 1–64 character printable alias and a unique port from 1 through 65535.
- `BridgeStore::endpoint` reuses an existing device's persisted port, fails with `PortInUse` if that loopback port is occupied, and never silently assigns another port. For a new device it tries the requested port or scans upward from `first_port` while skipping assigned and occupied ports.
- Alias conflicts, explicitly requested ports already assigned to another device, non-loopback bind addresses, invalid aliases and invalid ports are rejected before creating a mapping. `rename` preserves the port while enforcing unique aliases.
- `BridgeEndpoint` holds the bound loopback `TcpListener` and exposes its mapping, local address and listener for a future bridge runtime.

`BridgeRuntime::from_endpoint` takes a bound `BridgeEndpoint`, relay address, outer membership client endpoint and inner end-to-end client endpoint. Each accepted local connection gets the next nonzero stream identifier, connects outbound to the relay over membership TLS, sends a bridge route request, completes end-to-end TLS to the device, then copies bytes transparently in both directions with `copy_bidirectional`. Handshake work is bounded by a configurable timeout (5 seconds by default); failures close the local connection. ADB bytes are never interpreted and never cross into a control channel.

Run `cargo test --locked -p adbwire-bridge`. Host tests verify persistence across reopen, stable port reuse, occupied existing-port refusal without remapping, alias uniqueness and rename, requested-port conflicts, storage permissions and non-loopback rejection. A second test runs the bridge against the loopback relay and a device test agent, forwards two local loopback connections over separate routes, completes inner mutual TLS and exchanges binary payloads in both directions. Tests bind only loopback ports and do not touch ADB or a real device.

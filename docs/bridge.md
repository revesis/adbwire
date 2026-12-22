# Bridge local endpoint mappings

`adbwire-bridge` persists a loopback port per device identity and opens the corresponding local TCP endpoint. It does not connect to a relay, authenticate a device, interpret ADB or modify Android authorization.

- `BridgeStore::open(data_dir)` requires an owner-only 0700 directory and creates `bridge.db` as an owner-only 0600 single regular file with SQLite `NOFOLLOW`.
- Each mapping stores a 32-byte device identifier, a unique 1–64 character printable alias and a unique port from 1 through 65535.
- `BridgeStore::endpoint` reuses an existing device's persisted port, fails with `PortInUse` if that loopback port is occupied, and never silently assigns another port. For a new device it tries the requested port or scans upward from `first_port` while skipping assigned and occupied ports.
- Alias conflicts, explicitly requested ports already assigned to another device, non-loopback bind addresses, invalid aliases and invalid ports are rejected before creating a mapping. `rename` preserves the port while enforcing unique aliases.
- `BridgeEndpoint` holds the bound loopback `TcpListener` and exposes its mapping, local address and listener for a future bridge runtime.

Run `cargo test --locked -p adbwire-bridge`. Host tests verify persistence across reopen, stable port reuse, occupied existing-port refusal without remapping, alias uniqueness and rename, requested-port conflicts, storage permissions and non-loopback rejection. Tests bind only loopback ephemeral ports and do not touch ADB or a device.

# Configuration v1

`adbwire config example server` and `adbwire config example bridge` write TOML to stdout. Redirect to a new file if needed. No credentials or device identifiers are generated.

`adbwire config check <file> [--role server|bridge] [--json]` reads up to 64 KiB of UTF-8 TOML. Use `-` instead of a path for stdin. Validation never opens network sockets, resolves names, checks port availability, starts a daemon or changes files. A valid configuration is not evidence of connectivity or authorization.

## Schema

Set `version = 1` at the top level, before any table. Define exactly one role table. Unknown keys and unsupported versions fail validation.

| Field | Required or default | Meaning |
| --- | --- | --- |
| server.public_endpoint | Required | Address advertised to clients |
| server.listen | Required | Non-empty list of numeric socket addresses |
| server.max_devices | 100 | Device registration limit |
| server.max_sessions | 50 | Concurrent session limit |
| bridge.relay | Required | Address of the relay |
| bridge.bind | 127.0.0.1 | Numeric loopback IP only, e.g. ::1 |
| bridge.first_port | 15555 | First candidate port for future local allocation |
| transport.mode | auto | auto, quic, or tcp; tcp means TCP with TLS, never plaintext |

Limits and ports are integers from 1 through 65535. Endpoints accept ASCII DNS names, IPv4 or bracketed IPv6 with an explicit port. Do not include a URI scheme, path, credentials or zone ID. The example domain is a placeholder.

The server template advertises port 443 and declares container listeners on port 7443. A future container deployment must map the appropriate UDP and TCP ports. Wildcard and specific listeners cannot overlap within an address family. The dual-stack example assumes separate IPv4 and IPv6-only sockets.

## Automation

With `--json`, success and validation failures each produce one JSON object on stdout. Without it, failures go to stderr. Configuration values are not echoed in errors. Schema offsets are zero-based bytes, not character positions.

~~~json
{"mode":"auto","ok":true,"role":"bridge","version":1}
~~~

~~~json
{"error":"role","message":"expected a server configuration","ok":false}
~~~

Exit 0 means success, 1 means input or validation failure, and 2 means invalid command syntax. CLI syntax errors use standard text diagnostics. Branch on the error code, not the message: `io`, `size`, `encoding`, `schema`, `version`, `role`, `endpoint`, `listen`, `bind`.

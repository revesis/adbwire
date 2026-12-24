# Persistent relay membership registry

`adbwire-registry` stores relay member identities in SQLite and issues short-lived single-use enrollment invitations. It is a host-tested storage library with no network listener, CLI command, enrollment transport, production certificate issuer or Android integration.

## Storage boundary

`Registry::open(data_dir)` requires an owner-only 0700 data directory and creates or opens `registry.db` as an owner-only 0600 single regular file with SQLite `NOFOLLOW`. Unsafe directories, symlinks and group- or world-accessible database files fail closed.

Two tables are stored:

- `members` keeps the peer's complete DER SubjectPublicKeyInfo, member kind, optional device identifier, revoked flag and, for device members, the optional inner TLS server SPKI. The peer public key is the primary key; device identifiers are unique across device members, including revoked records.
- `invites` keeps only a SHA-256 hash of a 32-byte random enrollment token, the intended member kind, optional device identifier and an exclusive expiry time. The raw bearer token is returned once to the caller and is never written to the database, logs or error messages.

## Invitations and admission

`Registry::create_invite` accepts `Enrollment::Bridge` or `Enrollment::Device(DeviceId)`, a caller-supplied Unix timestamp in seconds and a lifetime from 1 through 600 seconds. `Registry::redeem` (or `redeem_with_inner` for device enrollment) runs an immediate SQLite transaction: it rejects missing, expired or reused invitations, existing active members, previously revoked peers and duplicate device identifiers, then inserts the member and deletes the invitation atomically. A failed redemption does not partially register a member or consume the invitation. Device enrollment stores the issued inner server SPKI returned by the PKI; legacy device rows may have none and fail closed when a bridge asks for it. Existing databases are migrated by adding the nullable `inner_spki` column.

`Registry::revoke` marks a registered peer revoked while retaining its record. `Registry::membership` builds an `adbwire_route::Membership` allowlist from active records only, so revoked and unregistered peers are excluded from the next allowlist supplied to `Endpoint::new_with_peers` or `Endpoint::accept_async_with_peers`. `revision` increments on successful redemption and effective revocation so a running loopback relay can detect changes. `members` lists active and revoked records. `prune_expired` removes expired invitations.

The [loopback relay](relay.md) now reads the registry for each accepted connection and polls the revision to close pending and active routes of revoked members. Enrollment over a network, certificate issuance and rotation, live TLS certificate revocation and production trust-curve choices remain unimplemented. The loopback relay is still a library used by host tests rather than a listener started by `adbwire server`.

## Local management commands

The `adbwire` CLI accesses the registry directly through the private data directory; it launches no listener and opens no admin network port.

~~~sh
adbwire registry invite --dir DIR --role bridge --ttl 300 --json
adbwire registry invite --dir DIR --role device --device-id HEX64 --ttl 300 --json
adbwire registry list --dir DIR --json
adbwire registry revoke --dir DIR --peer-spki HEX --json
~~~

The same operations are available through the private Unix admin socket of a running `adbwire server`:

~~~sh
adbwire admin invite --runtime-dir DIR --role bridge --ttl 300 --json
adbwire admin list --runtime-dir DIR --json
adbwire admin revoke --runtime-dir DIR --peer-spki HEX --json
~~~

These commands send one bounded JSON request over the owner-only admin socket; they do not access SQLite directly. The direct `adbwire registry` commands remain available for offline local administration.

The invitation token is printed once on stdout and stored only as its hash. Treat it as a one-time bearer secret. The device role requires a 64-character hexadecimal nonzero device identifier. CLI redemption is intentionally absent until an authenticated enrollment transport exists.

## Host test evidence

Run `cargo test --locked -p adbwire-registry`. Tests use a temporary private data directory and SQLite only.

- Single-use bridge and device invitations register members; reusing a token fails; the raw token is absent from the database bytes and the database is mode 0600.
- The generated membership allows matching bridge and device route requests and rejects wrong roles, wrong device identifiers and unknown pins.
- Lifetime bounds, the exclusive expiry boundary, invitation pruning and constructed unknown tokens are checked.
- Revocation removes a member from the generated allowlist, is idempotent, persists across reopening the database and prevents a revoked peer from enrolling again.
- Already-registered peers and duplicate device identifiers are rejected.
- Unsafe directory permissions are rejected.

No listener, DNS lookup, external network, stock ADB, Android device or production certificate authority is involved.

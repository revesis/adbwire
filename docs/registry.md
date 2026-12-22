# Persistent relay membership registry

`adbwire-registry` stores relay member identities in SQLite and issues short-lived single-use enrollment invitations. It is a host-tested storage library with no network listener, CLI command, enrollment transport, production certificate issuer or Android integration.

## Storage boundary

`Registry::open(data_dir)` requires an owner-only 0700 data directory and creates or opens `registry.db` as an owner-only 0600 single regular file with SQLite `NOFOLLOW`. Unsafe directories, symlinks and group- or world-accessible database files fail closed.

Two tables are stored:

- `members` keeps the peer's complete DER SubjectPublicKeyInfo, member kind, optional device identifier and a revoked flag. The peer public key is the primary key; device identifiers are unique across device members, including revoked records.
- `invites` keeps only a SHA-256 hash of a 32-byte random enrollment token, the intended member kind, optional device identifier and an exclusive expiry time. The raw bearer token is returned once to the caller and is never written to the database, logs or error messages.

## Invitations and admission

`Registry::create_invite` accepts `Enrollment::Bridge` or `Enrollment::Device(DeviceId)`, a caller-supplied Unix timestamp in seconds and a lifetime from 1 through 600 seconds. `Registry::redeem` runs an immediate SQLite transaction: it rejects missing, expired or reused invitations, existing active members, previously revoked peers and duplicate device identifiers, then inserts the member and deletes the invitation atomically. A failed redemption does not partially register a member or consume the invitation.

`Registry::revoke` marks a registered peer revoked while retaining its record. `Registry::membership` builds an `adbwire_route::Membership` allowlist from active records only, so revoked and unregistered peers are excluded from the next allowlist supplied to `Endpoint::new_with_peers`. `prune_expired` removes expired invitations.

The current `adbwire-relay` loopback test takes a membership snapshot at bind time and does not read this registry yet. Live revocation propagation into a running relay, enrollment over a network, certificate issuance and rotation, administration CLI/API and production trust-curve choices remain unimplemented.

## Host test evidence

Run `cargo test --locked -p adbwire-registry`. Tests use a temporary private data directory and SQLite only.

- Single-use bridge and device invitations register members; reusing a token fails; the raw token is absent from the database bytes and the database is mode 0600.
- The generated membership allows matching bridge and device route requests and rejects wrong roles, wrong device identifiers and unknown pins.
- Lifetime bounds, the exclusive expiry boundary, invitation pruning and constructed unknown tokens are checked.
- Revocation removes a member from the generated allowlist, is idempotent, persists across reopening the database and prevents a revoked peer from enrolling again.
- Already-registered peers and duplicate device identifiers are rejected.
- Unsafe directory permissions are rejected.

No listener, DNS lookup, external network, stock ADB, Android device or production certificate authority is involved.

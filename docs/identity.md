# Linux node identity

Provision an identity **once per node** using a dedicated unprivileged account. These commands are offline. They do not enroll a node, start a listener, issue a certificate or authorize ADB access. The management service does not provision or use keys at startup.

~~~sh
cargo build --locked -p adbwire
dir="$HOME/.local/share/adbwire/identity"
target/debug/adbwire identity init --role server --dir "$dir"
target/debug/adbwire identity show --role server --dir "$dir" --json
~~~

On the bridge host, use `--role bridge` instead. Each init generates a fresh Ed25519 key with ring and the operating system RNG. Separate files (`server.key` and `bridge.key`) permit independent identities on a shared host. Role selects a file; it is not a cryptographic claim or a permission. Never copy an identity to a different node.

## Public representation

Both commands return the same public metadata. The digest is SHA-256 of the 32 raw Ed25519 public key bytes, encoded as 64 lowercase hex digits. The node ID is `ed25519:<digest>`; the fingerprint is `sha256:<digest>`. This is **not** a digest of an X.509 certificate or a SubjectPublicKeyInfo wrapper. Renewing a certificate with the same key would preserve the node ID. A different key means a different identity. Compare the full fingerprint over an independently trusted channel; displaying an ID is not proof of private key possession.

## Storage and recovery

- Use a local Linux filesystem supporting atomic no-replace rename and directory sync. Use trusted parent directories, no symlinks or `..` components. The final directory must be owned by the effective user with mode 0700.
- The key is unencrypted PKCS#8 DER, stored as an owner-only, single-link regular file (0600). Protect the host, volume and any backups. This is not hardware-backed storage. Do not put keys in TOML, images, source control, logs or support bundles.
- Init syncs a private temporary file before publishing it without replacement. Concurrent attempts cannot overwrite a winner. A crash can leave a sensitive `.pending-*.key` file; show never selects these files. If storage reports an error, check with show before retrying: publication can precede a failed directory sync.
- Show never writes or regenerates a key. Failure exits 1. With `--json`, inspect `error`: `identity_exists`, `identity_missing`, `identity_unsafe`, `identity_invalid`, `identity_generate` or `identity_storage`. Restore a trusted backup rather than silently substituting another identity.

The in-process transport library loads validated PKCS#8 bytes through `adbwire-identity::load_pkcs8`; the CLI still exposes only public metadata. See [authenticated transport](transport.md) for the TLS 1.3 byte channel built on this storage boundary.

## Offline TLS interoperability tests

Run `cargo test --locked -p adbwire-identity tls_tests`. The test harness loads newly provisioned keys through the same file checks as `identity show`. It uses rcgen to issue ephemeral test certificates and rustls to exchange real TLS records in memory. No listener, DNS query, system root store or persistent CA is involved.

- Require TLS 1.3 and client certificates. A TLS 1.2-only client exists solely for a negative test.
- Verify chain, validity period, purpose and server name with rustls. Independently compare both leaf public keys (complete DER SubjectPublicKeyInfo) with expected pins before releasing either connection to test application code. These pins are not hashes of a certificate or the CLI's raw-key digest.
- Reissue the server certificate with the same key and a different serial. Both handshakes must match the original pins and exchange test data in both directions.
- Reject an unrelated issuer, unexpected public key on either endpoint, absent client certificate, wrong server name, expired certificate and wrong extended key usage.

The in-memory harness controls both endpoints and checks pins after the TLS handshake. A pin failure rejects the connection at the application boundary, not inside the TLS verifier. This is not an enrollment protocol, a choice of production CA, or evidence of authenticated network sessions. The TLS dependencies are test-only. Android key custody, runtime authentication, enrollment and revocation remain separate work.

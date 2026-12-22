# Development CA and certificate issuance

`adbwire-pki` creates a local owner-only Ed25519 development CA and issues member certificates for existing identity keys. It is not a production PKI, enrollment protocol or forward-secret certificate lifecycle.

~~~sh
adbwire pki init --dir DIR --json
adbwire pki issue --dir DIR --identity-dir ID --role bridge|server \
  --usage client|server|both --name HOSTNAME --out CERT.der --json
adbwire device-config --output FILE --relay HOST:PORT --device-id HEX64 \
  --membership-identity-dir DIR --inner-identity-dir DIR \
  --membership-certificate DER --inner-certificate DER --root CA.der \
  --relay-server-name NAME --relay-pin HEX \
  --bridge-server-name NAME --bridge-pin HEX
~~~

`pki init` writes `ca.key` and `ca.der` into an owner-only 0700 directory as 0600 files and refuses overwrites. `pki issue` loads the identity key with existing checks, prints the complete DER SPKI pin (hex) and writes the signed certificate. `device-config` writes the Android development JSON with mode 0600; it does not copy files or perform enrollment. The CA key is unencrypted local development material and must not be committed or shared.

Run `cargo test --locked -p adbwire-pki`. The host test creates a CA, reopens it, issues client and server certificates, and completes a real mutual TLS 1.3 handshake through `adbwire-transport`. CLI tests verify issuance and device-config output.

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

`adbwire server --pki-dir DIR --enroll-bind HOST:PORT` enables both admin-socket issuance and a separate server-authenticated TLS 1.3 enrollment listener on the relay certificate/key. Non-loopback enrollment bind requires the same explicit `--relay-allow-public` opt-in. `adbwire device-bootstrap --runtime-dir DIR --output FILE --enroll HOST:PORT --relay HOST:PORT ... --ca-file CA.der` creates a one-time invite and writes a bootstrap JSON containing the token and CA certificate. Pass `--qr` to print a terminal QR code or `--qr-svg FILE` to write an owner-only SVG QR containing `adbwire://enroll?d=<base64url(gzip(minified bootstrap))>`. The Android Settings screen's **Scan enrollment QR** action (or an external scanner opening the `adbwire://enroll` link) decodes the bounded payload, writes `device-enroll.json` privately, generates device keys/CSRs, completes enrollment over TLS with relay pin verification and writes the final device-agent config. The server persists the issued inner server SPKI in the registry member record, so an authenticated bridge can resolve `device_pin` through the relay without reading files from the phone over USB. The bootstrap file is removed after success; replay of its token is rejected by the registry. The file picker and manual `device-enroll` bundle path remain available as fallbacks; legacy device enrollments made before inner-SPKI persistence fail closed until re-enrolled.

`adbwire server --pki-dir DIR` enables admin-socket certificate issuance. `adbwire device-enroll --runtime-dir DIR --output DIR --device-id HEX64 --relay HOST:PORT --relay-server-name NAME --relay-pin HEX --device-server-name NAME --bridge-pin HEX` creates two device identity keys, requests an invitation over the private admin socket, submits CSRs for membership/client and inner/server certificates, writes both certificates plus CA DER and `device-agent.json` into one output directory, and registers the device member atomically through the admin request. It still requires pushing the output to app-private storage in this development build.

`pki init` writes `ca.key` and `ca.der` into an owner-only 0700 directory as 0600 files and refuses overwrites. `pki issue` loads the identity key with existing checks, prints the complete DER SPKI pin (hex) and writes the signed certificate. `device-config` writes the Android development JSON with mode 0600; it does not copy files or perform enrollment. The CA key is unencrypted local development material and must not be committed or shared.

Run `cargo test --locked -p adbwire-pki`. The host test creates a CA, reopens it, issues client and server certificates, and completes a real mutual TLS 1.3 handshake through `adbwire-transport`. CLI tests verify issuance and device-config output.

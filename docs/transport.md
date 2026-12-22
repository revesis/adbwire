# Authenticated byte transport

`adbwire-transport` provides the authenticated stream primitive used by a future relay and bridge runtime. It does not create sockets, listeners, routes, enrollment records or Android integrations by itself.

## API boundary

An `Endpoint` is configured from four explicit inputs:

- A Linux node role and checked identity directory. The private key is loaded through the same owner and permission checks as `identity show`.
- A caller-supplied certificate chain and trust roots. Production certificate issuance and distribution are not implemented.
- A server name validated by rustls during the client handshake.
- The peer's complete DER SubjectPublicKeyInfo pin, compared exactly after the TLS handshake.

The endpoint requires TLS 1.3 and mutual certificates. Both roles reject TLS 1.2. The certificate verifier checks chain, validity, name and extended key usage; the transport then checks the peer public-key pin before it accepts or exposes application bytes.

`Endpoint::new` pins one peer. `Endpoint::new_with_peers` lets a server allowlist several pinned members while clients remain limited to one expected server pin. The accepted channel exposes the exact matched peer pin through `Channel::peer_spki`; callers must use that verified result rather than a claimed identifier.

The client uses `Endpoint::connect` and the server uses `Endpoint::accept` over any caller-provided `Read + Write` byte stream. Tokio callers use `connect_async` and `accept_async` over any caller-provided `AsyncRead + AsyncWrite` stream; `AsyncChannel` implements the Tokio traits and exposes the same matched `peer_spki`. A server may use `accept_async_with_peers` with a freshly checked allowlist for each connection. Both forms share the same TLS 1.3, certificate, pin and readiness rules. Both complete the TLS handshake, verify the local endpoint's expected peer pin, and exchange an internal readiness marker before returning a `Channel`. The readiness exchange prevents one endpoint from exposing a channel when its peer rejected the pin. A peer that fails authentication closes the transport without sending the marker. Callers own I/O timeouts and deadline scheduling; the library performs blocking I/O and has no retry or fallback.

`Channel` implements `Read` and `Write` and deliberately does not expose the underlying encrypted stream. `Channel::close` sends TLS `close_notify` and flushes it. The caller still closes the underlying I/O. This type carries opaque bytes and does not interpret ADB, pairing, control or session messages.

## Host test evidence

Run `cargo test --locked -p adbwire-transport`. Tests use persisted identities, an ephemeral test CA, real rustls TLS 1.3 records and paired local Unix streams. No listener or network interface is opened.

- A local forwarding proxy relays the encrypted records between client and server. Application payloads cross in both directions and are absent from the captured relay bytes; the internal readiness marker is absent as well.
- Reissuing a certificate with the same key and a new serial preserves the peer pin and authenticated data exchange.
- An unexpected peer public key on either endpoint returns `PeerIdentity` on that endpoint and prevents either side from exposing a channel.
- An unrelated CA fails in both directions.
- Swapping client and server operations fails with `Configuration`.
- A server allowlists two pinned peers and reports the matched identity for each; an unlisted peer is rejected. Clients reject multiple expected server pins.
- An asynchronous channel exchanges binary data in both directions and reports the matched peer pins.

The [offline TLS interoperability lab](identity.md#offline-tls-interoperability-tests) continues to cover additional negative certificate cases, including missing client certificates and TLS 1.2-only peers. These are host tests with test credentials, not production authentication, an enrollment protocol or evidence that a stock ADB connection works.

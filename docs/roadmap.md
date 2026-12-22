# Risk-driven milestones

Rust candidate filtering and the Flutter diagnostic UI have host tests. An API 30 phone resolved a debugging advertisement twice, matching a local interface and the active ADB port. The short local timer survived activity recreation on API 30. One explicitly confirmed, connect-only TCP check from the ordinary app reached the local debugging port and closed. The offline approval rehearsal exercised Rust-backed decisions, expiry and lifecycle cancellation on API 30. An authenticated TLS 1.3 byte-stream library forwards opaque bytes over host-tested local streams. A bounded local route skeleton pairs bridge and device stream requests and forwards opaque inner TLS bytes. Server transport endpoints can allowlist multiple pinned members, route admission checks the verified peer pin against member role and device identity, a loopback-only relay host test forwards an inner mutual TLS stream between admitted bridge and device members, a private SQLite registry issues single-use invitations, persists members and excludes revoked pins from the next generated allowlist, the loopback relay dynamically reads that registry and closes pending or active routes of revoked members, the private admin socket exposes invitation, listing and revocation operations, `adbwire server` can start the loopback relay in-process with explicit development certificate inputs, the bridge persists stable device-to-loopback-port mappings without silently reassigning conflicts, its runtime forwards local loopback connections over the authenticated relay and end-to-end TLS in host tests, a device control/data runtime completes the same host loop against a local TCP adbd stand-in, and a local development CA issues member certificates and writes Android device-agent configuration. Native pairing and authenticated ADB remain unverified.

| Phase | Exit criterion |
| --- | --- |
| 0. Foundation | Workspace checks pass; Android SDK and Flutter build a debug shell. |
| 1. Android feasibility | Record unprivileged discovery, local reachability and stock pairing results on API 30. Document fallbacks before committing to the relay design. |
| 2. Vertical slice | One authorized phone and one bridge complete a stock ADB round trip over an encrypted relay. |
| 3. Transport | Exercise dual stack, mixed TCP/QUIC legs, fault recovery and authentication failures. |
| 4. Device management | Exercise enrollment, revocation, session expiry, takeover and port persistence. |
| 5. Android UI | Verify visible sessions, stop controls and diagnostics across UI recreation. |
| 6. Operations | Test CLI, local admin socket, Compose and persistent state. |
| 7. Release | Publish reproducible test results and checksums for tested targets. |

No release implies cross-device compatibility without test evidence.

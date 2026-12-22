# Control protocol model (draft)

`adbwire-protocol` contains pure Rust checks. The Android JNI library uses the gate only in an isolated [offline rehearsal](android.md). The daemon does not use it. This is not a stable wire format. Run `cargo test --locked -p adbwire-protocol`.

## Input budget

The draft control version is 1. Validate the declared body length before allocation: 1 through 16,384 bytes inclusive. Reject unknown versions rather than guessing a compatible decoder. These bounds are not an ADB chunk limit, a TLS record limit, the TOML file limit, or the local admin API version. A future decoder must also validate actual bytes received, message types, fields and aggregate budgets.

## Exclusive phone gate

One `Gate` models one user-started run with a phone-owned trust set. An authenticated host is identified by the full SHA-256 digest of its raw Ed25519 key, never its alias. The gate cannot authenticate a caller. Supply only independently authenticated identities; never deserialize local calls or handles from the network.

| Before | Local input | After |
| --- | --- | --- |
| Idle | Trusted peer requests debug or pair | Pending, no data |
| Pending | Matching local approval | Active for the original host and purpose |
| Pending | Denial or prompt timeout | Idle |
| Active | Network loss during debugging with positive grace | Recovering, no data |
| Active | Network loss during pairing or zero grace | Idle |
| Recovering | Fresh matching peer authentication and local endpoint validation | Active with the original session deadline |
| Occupied | Disconnect, expiry, or revocation of the holder | Idle |
| Any | Stop or local clock regression | Stopped, terminal for this run |

An occupied slot rejects new requests, including during recovery. A mismatched peer on a current grant or recovery attempt cancels the slot. Late callbacks carry obsolete process-local handles and cannot approve or invalidate a replacement. Recheck with `authorize` immediately before use and honor its returned purpose exclusively. A pairing grant cannot become a debugging grant.

Supply a local monotonic elapsed time including suspend, sampled when processing each event. All deadlines are exclusive. Prompt time starts on request; session time starts on approval. Recovery expires at the earlier of the original session deadline and interruption time plus grace. The owner must schedule deadline wakeups, refresh the snapshot, close expired streams, cancel outstanding work, and persist revocations separately. The model performs no I/O or background work.

Only exclusive, ask-every-time behavior is modeled. Shared access, takeover, saved policies, persistent blocking, service restart policy and actual ADB recovery are deferred. No command replay or active stream resumption.

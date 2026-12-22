# Linux management service

This development build exposes local process health only. It does not start a relay, resolve the configured endpoint, bind the configured transport sockets, connect to Android or authorize sessions.

## Run from the repository root

Use a dedicated unprivileged account. Choose trusted parent directories on a local filesystem. The runtime directory is for transient state; the data directory survives restarts. Do not share either directory with another service.

~~~sh
cargo build --locked -p adbwire
target/debug/adbwire server \
  --config crates/config/examples/server.toml \
  --runtime-dir "$HOME/.local/run/adbwire" \
  --data-dir "$HOME/.local/share/adbwire"
~~~

In another terminal under the same account:

~~~sh
target/debug/adbwire admin status --runtime-dir "$HOME/.local/run/adbwire" --json
~~~

Omit both runtime arguments to use `$XDG_RUNTIME_DIR/adbwire` when XDG_RUNTIME_DIR is set. Stop with Ctrl+C or SIGTERM. Service lifecycle events go to stderr as JSON. Configuration is validated once at startup. Restart to apply changes.

## Health and storage

A successful query exits 0 and returns `ok: true` plus a `status` object. The PID, uptime and startup counter describe the local service. The mode and limits come from the configuration. **relay_active is false**: this is not a test of transport or ADB connectivity. A failed query exits 1; with `--json`, read the error from stdout.

The process creates private directories (0700) and refuses leaf symlinks, foreign owners and group or other permissions. The socket and SQLite file are mode 0600. The runtime directory lock excludes a second instance using the same directory. A refused stale socket can be reclaimed on restart. The database stores only a startup counter; no identities, access grants or payloads are persisted.

The local protocol accepts a fixed `status/1` line and replies with a JSON status object followed by EOF. Clients check the peer UID and API version. The service limits concurrent requests to 16 and applies a two-second deadline. This is a development interface, not a remote API.

## Container scope

For local smoke tests, use a non-root user, no network, a read-only root filesystem, a writable private runtime directory and a persistent data volume. Query health with the same UID via container exec. Do not publish ports or bind-mount the management socket outside the container. See the [Compose deployment and smoke test](../deploy/README.md).

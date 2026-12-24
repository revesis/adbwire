# Linux management service

This development build exposes local process health and optional loopback relay ingress. It does not resolve the configured public endpoint, bind the configured public transport sockets, connect to Android or authorize sessions.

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

## Launch profile

Instead of repeating the launch flags, pass a JSON profile with `--profile` (or `-p`):

~~~sh
target/debug/adbwire server --profile server-profile.json
~~~

~~~json
{
  "config": "server.toml",
  "runtime_dir": "run",
  "data_dir": "data",
  "relay_bind": "127.0.0.1:17443",
  "identity_dir": "relay-identity",
  "relay_cert": "relay.der",
  "relay_ca": "ca.der",
  "relay_server_name": "relay.example.org",
  "allow_public": true,
  "pki_dir": "pki",
  "enroll_bind": "0.0.0.0:17444"
}
~~~

Relative paths resolve against the profile file's directory. The profile is bounded to 64 KiB and rejects unknown fields. It holds paths, addresses and the public server name only; private keys remain in the identity directory. Do not combine `--profile` with explicit server launch flags. `relay_bind`, `identity_dir`, `relay_cert`, `relay_ca`, `relay_server_name` and `enroll_bind` follow the same all-or-nothing relay validation as the flags.

## Optional loopback relay

Pass all five relay options together to start the [loopback relay](relay.md) in the same process and Tokio runtime:

~~~sh
target/debug/adbwire server --config FILE \
  --runtime-dir DIR --data-dir DIR \
  --relay-bind 127.0.0.1:0 \
  --identity-dir DIR \
  --relay-cert relay.der --relay-ca ca.der \
  --relay-server-name relay.test
~~~

The bind address must be loopback unless `--relay-allow-public` is supplied explicitly. Without that opt-in a non-loopback address is rejected at startup. The identity directory uses the checked `server.key` file; the certificate chain and trust root are caller-supplied DER files of at most 64 KiB. They are development inputs and not a production certificate-issuance or enrollment flow. The relay uses the same registry and `max_sessions` route limit as the service, and the admin socket exposes the bound relay address. Without the options the relay remains inactive.

## TLS passthrough behind a reverse proxy

A public relay can sit behind a TCP/SNI passthrough proxy such as nginx stream with `ssl_preread`. Forward the chosen SNI to the loopback relay listener without terminating TLS; the relay must see the original mTLS connection and client certificate. Do not route other HTTP server blocks to the relay, and do not expose the admin socket. Keep the proxy configuration allowlisted by exact SNI so unrelated TLS traffic reaches its intended HTTPS backend.

```nginx
stream {
    map $ssl_preread_server_name $adbwire_upstream {
        relay.example.org 127.0.0.1:17443;
        default 127.0.0.1:8443;
    }
    server { listen 443; ssl_preread on; proxy_pass $adbwire_upstream; }
}
```

Use a real hostname covered by the relay certificate; clients verify both the chain/name and the pinned SPKI. This keeps the relay loopback-only while presenting standard TCP 443 on the public interface.

## Health and storage

A successful query exits 0 and returns `ok: true` plus a `status` object. The PID, uptime and startup counter describe the local service. The mode and limits come from the configuration. `relay_active` is true only when the optional loopback listener started; `relay_address` reports its bound address. Neither field proves ADB connectivity or authorization. A failed query exits 1; with `--json`, read the error from stdout.

The process creates private directories (0700) and refuses leaf symlinks, foreign owners and group or other permissions. The socket and SQLite file are mode 0600. The runtime directory lock excludes a second instance using the same directory. A refused stale socket can be reclaimed on restart. The startup database stores only a startup counter. The service also opens the [membership registry](registry.md) under `data/registry` (directory 0700, database 0600) and serves local invite/list/revoke requests over the same private admin socket. Raw invitation tokens are returned to the CLI once and never stored.

The local protocol accepts the fixed `status/1` line or one bounded JSON registry request line. Supported operations are `registry_invite`, `registry_list` and `registry_revoke`, invoked through `adbwire admin invite|list|revoke`. Clients check the peer UID and API version; responses are bounded to 64 KiB. The service limits concurrent requests to 16 and applies a two-second deadline. This is a development interface, not a remote API.

## Container scope

For local smoke tests, use a non-root user, no network, a read-only root filesystem, a writable private runtime directory and a persistent data volume. Query health with the same UID via container exec. Do not publish ports or bind-mount the management socket outside the container. See the [Compose deployment and smoke test](../deploy/README.md).

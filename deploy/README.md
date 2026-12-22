# Local management container

This is a development deployment, not an ADB relay. There is no network, no published port and no remote management interface. A healthy container means that the local management API answered, not that a device is connected.

## Prepare and run

Run from the repository root. Use native Linux with stable Rust, the matching musl target, Bash, and either musl-gcc (e.g. musl-tools on Ubuntu) or Zig. The primary test platform is x86_64 Linux. The scripts also accept native aarch64 Linux. The container does not require Rust, a shell or a system SQLite installation.

~~~sh
rustup target add "$(uname -m)-unknown-linux-musl"
deploy/prepare.sh
podman compose -p adbwire -f deploy/compose.yaml build
podman compose -p adbwire -f deploy/compose.yaml up -d
podman compose -p adbwire -f deploy/compose.yaml ps
podman compose -p adbwire -f deploy/compose.yaml exec -T adbwire /bin/adbwire admin status --json
podman compose -p adbwire -f deploy/compose.yaml down
~~~

For Docker Compose v2, substitute `docker compose` for `podman compose`. See [development](../docs/development.md) for Podman provider setup.

The prepare step uses the locked Cargo dependencies to build a static release binary. Only the staged files under the ignored `deploy/.build` directory are needed by the scratch image. By default it includes the example server configuration. To change it, pass a path to `deploy/prepare.sh`, then rebuild and recreate the service. **The configuration is baked into the image. Never include secrets or private keys.** Keep the image local; no registry is required once dependencies are cached.

## Runtime boundaries

- The process runs as UID/GID 10001, with all capabilities dropped and privilege escalation disabled.
- The root filesystem is read-only. A temporary filesystem at `/run` contains the private `adbwire/admin.sock` endpoint. Use exec, not a host socket mount.
- The named volume at `/state` holds `db/adbwire.db`. Keep the project name stable across restarts. Ordinary `down` preserves the volume; `down -v` deletes it.
- The health check executes the CLI directly. No curl, shell, or HTTP service is used.
- The current storage schema only records startup counts. See [server behavior](../docs/server.md).

## Optional local identity

With the service running, explicitly provision a [server identity](../docs/identity.md) once and inspect it later:

~~~sh
podman compose -p adbwire -f deploy/compose.yaml exec -T adbwire /bin/adbwire identity init --role server --dir /state/identity
podman compose -p adbwire -f deploy/compose.yaml exec -T adbwire /bin/adbwire identity show --role server --dir /state/identity --json
~~~

The volume now contains a private key. Do not clone it to other nodes. Removing the volume destroys this identity. Service startup does not generate a replacement or enable a relay.

## Reproducible smoke test

After preparing the binary, run `deploy/smoke.sh podman` or `deploy/smoke.sh docker` with Python 3 available on the host. This builds the local development image, starts a separate temporary Compose project, waits for automatic health checks, recreates the service with the same volume, checks that starts advance from 1 to 2 with the relay inactive and the same local server identity, then removes the temporary project and volume. It leaves the image in the local cache.

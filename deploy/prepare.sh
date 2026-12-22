#!/usr/bin/env bash
# Stage a static native Linux binary for the scratch image.
set -euo pipefail
cd "$(dirname "$0")/.."
case "$(uname -sm)" in
    "Linux x86_64"|"Linux aarch64") ;;
    *) echo "Expected a native x86_64 or aarch64 Linux host." >&2; exit 1 ;;
esac
target="$(uname -m)-unknown-linux-musl"
if ! command -v musl-gcc >/dev/null && command -v zig >/dev/null; then
    export "CC_${target//-/_}=$PWD/deploy/zig-cc"
fi
cargo build --locked --release --target "$target" --target-dir target -p adbwire
bin="target/$target/release/adbwire"
"$bin" config check "${1:-crates/config/examples/server.toml}" --role server
install -d deploy/.build/state
if [[ -n "$(ls -A deploy/.build/state)" ]]; then
    echo "Refusing to stage a non-empty state directory." >&2
    exit 1
fi
install -m 0755 "$bin" deploy/.build/adbwire
install -m 0644 LICENSE-MIT LICENSE-APACHE deploy/.build/
install -m 0644 "${1:-crates/config/examples/server.toml}" deploy/.build/server.toml

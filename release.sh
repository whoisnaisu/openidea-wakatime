#!/bin/sh
# Builds, signs and checks the release package: ./release.sh <key-file>
#
# Local paths in the compiled code (the Cargo home folder and this checkout)
# are rewritten, so the package doesn't carry your home folder or user name.
# Works in Git Bash on Windows, and on macOS and Linux.
set -eu
cd "$(dirname "$0")"
key=${1:?usage: ./release.sh <key-file>}

native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s\n' "$1"; fi; }
cargo_home=$(native "${CARGO_HOME:-$HOME/.cargo}")
here=$(native "$(pwd)")
# One flag per field (0x1f-separated), so paths with spaces stay whole.
CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037%s' "--remap-path-prefix=$cargo_home=/cargo" "--remap-path-prefix=$here=/src")
export CARGO_ENCODED_RUSTFLAGS

id=$(sed -n 's/^id = "\(.*\)"$/\1/p' plugin.toml | head -n 1)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' plugin.toml | head -n 1)
out="dist/$id-$version.oiplugin"

openidea-plugin build
if grep -a -q -F -e "$cargo_home" -e "$here" dist/plugin.wasm; then
  echo "dist/plugin.wasm still contains a local path; not packing it" >&2
  exit 1
fi
openidea-plugin pack . --key "$key" --publisher "${id%%.*}" --out "$out"
openidea-plugin check "$out"
if command -v sha256sum >/dev/null 2>&1; then sha256sum "$out"; else shasum -a 256 "$out"; fi

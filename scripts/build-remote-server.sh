#!/usr/bin/env bash
# Builds ferrum-remote-server, the program FerrumIDE uploads to SSH hosts and
# dev containers, for every platform it supports:
#   scripts/build-remote-server.sh <out-dir> [triple ...]
# Writes <out-dir>/ferrum-remote-server-<triple> for each triple (default: all
# four below), stripped. These are the names
# editor/crates/remote/src/binaries.rs looks for next to `ferrumeditor`;
# release-local.sh, build-linux.sh, bundle-macos.sh and package-deb.sh copy
# them from REMOTE_SERVER_DIR=<out-dir> into FerrumIDE's releases.
#
# The Linux builds are static (musl) and come from Docker, with the image and
# cargo volumes of scripts/build-linux.sh: amd64 emulated (Rosetta in Docker
# Desktop), arm64 native on Apple Silicon. The macOS builds run cargo here,
# in target/remote-server, so the stripped profile leaves the app builds in
# target/ alone.
set -euo pipefail

[ $# -ge 1 ] || { echo "usage: $0 <out-dir> [triple ...]" >&2; exit 2; }
root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$1"
out="$(cd "$1" && pwd)"
shift
[ $# -gt 0 ] || set -- \
  x86_64-unknown-linux-musl aarch64-unknown-linux-musl \
  x86_64-apple-darwin aarch64-apple-darwin
package=ferrumeditor-remote-server
binary=ferrum-remote-server
# Symbols are most of the file, and the server is uploaded on first connect.
export CARGO_PROFILE_RELEASE_STRIP=symbols

for triple in "$@"; do
  echo "=== $binary: $triple" >&2
  case "$triple" in
    x86_64-apple-darwin | aarch64-apple-darwin)
      rustup target add "$triple" >/dev/null
      CARGO_TARGET_DIR="$root/target/remote-server" \
        cargo build --manifest-path "$root/Cargo.toml" --release --locked \
        --target "$triple" -p "$package" --bin "$binary"
      cp "$root/target/remote-server/$triple/release/$binary" "$out/$binary-$triple"
      ;;
    x86_64-unknown-linux-musl | aarch64-unknown-linux-musl)
      case "$triple" in
        x86_64-*) arch=amd64 ;;
        *) arch=arm64 ;;
      esac
      toolchain="$(sed -n 's/^channel = "\(.*\)"/\1/p' "$root/rust-toolchain.toml")"
      image="ferrum-linux-build:$toolchain-$arch"
      docker build --platform "linux/$arch" --build-arg "RUST_TOOLCHAIN=$toolchain" \
        -t "$image" "$root/packaging/linux" >&2
      docker run --rm --platform "linux/$arch" \
        -v "$root:/src:ro" \
        -v "$out:/out" \
        -v "ferrum-cargo-registry-$arch:/usr/local/cargo/registry" \
        -v "ferrum-cargo-git-$arch:/usr/local/cargo/git" \
        -v "ferrum-target-musl-$arch:/target" \
        -e CARGO_TARGET_DIR=/target \
        -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" \
        -e CARGO_PROFILE_RELEASE_STRIP \
        -w /src "$image" bash -euo pipefail -c '
          cargo build --release --locked --target "$1" -p "$2" --bin "$3"
          bin="/target/$1/release/$3"
          # It must run in any container: no interpreter, no shared libraries.
          if ! file "$bin" | grep -q "statically linked\|static-pie linked"; then
            file "$bin" >&2
            echo "error: $bin is not statically linked" >&2
            exit 1
          fi
          cp "$bin" "/out/$3-$1"
        ' _ "$triple" "$package" "$binary"
      ;;
    *) echo "error: unsupported triple '$triple'" >&2; exit 2 ;;
  esac
  chmod 755 "$out/$binary-$triple"
done

ls -l "$out" >&2

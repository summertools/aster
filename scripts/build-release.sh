#!/bin/sh
# Build release archives for macOS (Intel 10.15+ and Apple Silicon).
#
# Usage: sh scripts/build-release.sh
# Output: dist/aster-v<version>-macos-x86_64.tar.gz
#         dist/aster-v<version>-macos-aarch64.tar.gz
#         dist/SHA256SUMS
#
# Requires: Rust with the x86_64-apple-darwin and aarch64-apple-darwin targets,
# Xcode command line tools, tar, and shasum.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
[ -n "$version" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
tag="v$version"
mkdir -p dist

build_macos() {
    target="$1"
    label="$2"
    deployment="$3"
    echo "Building $target (minimum macOS $deployment)…"
    MACOSX_DEPLOYMENT_TARGET="$deployment" cargo build --release --locked --target "$target"
    stage=$(mktemp -d "${TMPDIR:-/tmp}/aster-release.XXXXXX")
    trap 'rm -rf "$stage"' EXIT HUP INT TERM
    cp "target/$target/release/aster" "$stage/aster"
    chmod 0755 "$stage/aster"
    out="dist/aster-$tag-macos-$label.tar.gz"
    tar -czf "$out" -C "$stage" aster
    rm -rf "$stage"
    trap - EXIT HUP INT TERM
    echo "Wrote $out"
}

build_macos x86_64-apple-darwin x86_64 10.15
build_macos aarch64-apple-darwin aarch64 11.0

(
    cd dist
    rm -f SHA256SUMS
    for archive in aster-"$tag"-macos-*.tar.gz; do
        shasum -a 256 "$archive" >> SHA256SUMS
    done
    echo "Wrote dist/SHA256SUMS"
    cat SHA256SUMS
)

echo
echo "Verifying deployment targets:"
for target in x86_64-apple-darwin aarch64-apple-darwin; do
    printf '  %s: ' "$target"
    otool -l "target/$target/release/aster" | awk '/minos/ {print $2; exit}'
done

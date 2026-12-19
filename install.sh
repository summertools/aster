#!/bin/sh
# Install the Aster release binary for macOS (Intel x86_64 or Apple Silicon).
#
# This script is intentionally boring and works offline:
#   1. Prefer a prebuilt archive in ./dist matching this Mac's architecture.
#   2. Verify its SHA-256 digest against ./dist/SHA256SUMS.
#   3. Extract only the regular `aster` executable and install it atomically
#      into a user-owned directory on PATH (default ~/.local/bin).
#   4. If no archive is bundled, build from source with cargo (Rust 1.89+).
#
# It never uses sudo, never edits shell startup files, and never runs anything
# from the archive before installation.
#
# Usage:
#   sh install.sh                     Install the best matching archive / build
#   sh install.sh /path/to/aster      Install an explicit binary you trust
#   ASTER_BIN_DIR="$HOME/bin" sh install.sh
#
# Environment:
#   ASTER_BIN_DIR   Destination directory (default: ~/.local/bin or $XDG_BIN_HOME)
#   ASTER_ARCHIVE   Explicit .tar.gz archive to verify and install

set -eu

usage() {
    cat <<'EOF'
Install Aster for macOS.

Usage:
  install.sh                Use prebuilt dist/aster-v*-macos-<arch>.tar.gz when
                            present, otherwise build from source with cargo.
  install.sh PATH           Install an explicit aster binary you trust.

Environment:
  ASTER_BIN_DIR   Destination directory (default: ~/.local/bin).
  ASTER_ARCHIVE   Explicit archive (.tar.gz) to verify against SHA256SUMS.

The installer never uses sudo and never modifies shell startup files.
EOF
}

die() {
    printf 'aster-install: %s\n' "$*" >&2
    exit 1
}

log() {
    printf '%s\n' "$*"
}

tmp=""
tmp_target=""

cleanup() {
    if [ -n "$tmp_target" ]; then
        rm -f "$tmp_target"
    fi
    if [ -n "$tmp" ]; then
        rm -rf "$tmp"
    fi
    tmp_target=""
    tmp=""
}
trap cleanup EXIT
trap 'cleanup; exit 1' HUP INT TERM

explicit_binary=""
if [ "$#" -gt 1 ]; then
    usage >&2
    exit 2
fi
if [ "$#" -eq 1 ]; then
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        *)
            explicit_binary="$1"
            ;;
    esac
fi

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
umask 077

# Resolve destination directory.
if [ -n "${ASTER_BIN_DIR:-}" ]; then
    bin_dir="$ASTER_BIN_DIR"
elif [ -n "${HOME:-}" ]; then
    bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
else
    die "HOME is not set; set ASTER_BIN_DIR to choose an install directory"
fi
case "$bin_dir" in
    "~/"*)
        [ -n "${HOME:-}" ] || die "cannot expand ~ without HOME"
        bin_dir="$HOME/${bin_dir#~/}"
        ;;
esac
[ -n "$bin_dir" ] || die "install directory is empty"
[ "$bin_dir" = "/" ] && die "refusing to install directly into /"
bin_dir=${bin_dir%/}
[ -n "$bin_dir" ] || die "install directory is empty"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/aster-install.XXXXXX") || die "could not create a temporary directory"

install_binary() {
    source_bin="$1"
    [ -f "$source_bin" ] && [ ! -L "$source_bin" ] || die "source is not a regular executable file"
    [ -x "$source_bin" ] || die "source binary is not executable"

    mkdir -p "$bin_dir" || die "could not create $bin_dir"
    [ -d "$bin_dir" ] || die "$bin_dir is not a directory"
    [ -w "$bin_dir" ] || die "$bin_dir is not writable; choose a user-owned directory with ASTER_BIN_DIR"

    target="$bin_dir/aster"
    [ ! -d "$target" ] || die "$target is a directory"

    tmp_target=$(mktemp "$bin_dir/.aster.XXXXXX") || die "could not create a staging file"
    cp "$source_bin" "$tmp_target" || die "could not stage the new executable"
    chmod 0755 "$tmp_target" || die "could not set executable permissions"
    if ! version=$("$tmp_target" --version 2>/dev/null); then
        printf 'aster-install: the binary could not run on this Mac.\n' >&2
        printf 'If Gatekeeper quarantined a downloaded archive, allow it in System Preferences > Security & Privacy, or verify the SHA-256 and run:\n  xattr -d com.apple.quarantine "%s"\n' "$bin_dir/aster" >&2
        die "aborting before replacing $target"
    fi
    mv -f "$tmp_target" "$target" || die "could not replace $target"
    tmp_target=""

    case ":${PATH:-}:" in
        *":$bin_dir:"*) ;;
        *)
            printf 'warning: %s is not on PATH\n' "$bin_dir" >&2
            printf '  add it with: export PATH="%s:$PATH"\n' "$bin_dir" >&2
            ;;
    esac

    log "Installed $version at $target"
}

# 1. Explicit binary path: user takes responsibility for trust.
if [ -n "$explicit_binary" ]; then
    if [ ! -f "$explicit_binary" ]; then
        die "no such file: $explicit_binary"
    fi
    log "Installing explicit binary $explicit_binary (checksum verification skipped)"
    install_binary "$explicit_binary"
    exit 0
fi

# 2. Determine platform for bundled archives.
os=$(uname -s 2>/dev/null || true)
arch_raw=$(uname -m 2>/dev/null || true)
[ "$os" = "Darwin" ] || die "prebuilt archives are for macOS; on $os build from source with 'cargo build --release --locked' and pass the binary to install.sh"
case "$arch_raw" in
    x86_64) arch="x86_64" ;;
    arm64|aarch64) arch="aarch64" ;;
    *) die "unsupported Mac architecture: $arch_raw" ;;
esac

verify_and_extract() {
    archive="$1"
    [ -f "$archive" ] || die "archive not found: $archive"
    archive_dir=$(dirname -- "$archive")
    archive_name=$(basename -- "$archive")
    sums="$archive_dir/SHA256SUMS"
    [ -f "$sums" ] || die "missing $sums; refusing to install an unverified archive"

    line=$(grep -E "^[0-9a-fA-F]{64}  ${archive_name}\$" "$sums" || true)
    [ -n "$line" ] || die "no SHA-256 entry for $archive_name in $sums"
    [ "$(printf '%s\n' "$line" | wc -l | tr -d ' ')" = "1" ] || die "ambiguous checksum entry for $archive_name"

    if command -v shasum >/dev/null 2>&1; then
        (cd "$archive_dir" && printf '%s\n' "$line" | shasum -a 256 -c - >/dev/null 2>&1) || die "SHA-256 verification failed for $archive_name"
    elif command -v sha256sum >/dev/null 2>&1; then
        (cd "$archive_dir" && printf '%s\n' "$line" | sha256sum -c - >/dev/null 2>&1) || die "SHA-256 verification failed for $archive_name"
    else
        die "no SHA-256 verifier found (shasum or sha256sum is required)"
    fi
    log "SHA-256 verified for $archive_name"

    command -v tar >/dev/null 2>&1 || die "tar is required"
    entries=$(tar -tzf "$archive") || die "could not inspect archive $archive_name"
    found=0
    while IFS= read -r entry; do
        case "$entry" in
            ""|aster|./aster) [ "$entry" = "" ] || found=1 ;;
            /*|*..*|*/) die "archive contains an unsafe path: $entry" ;;
            *) die "archive contains an unexpected entry: $entry" ;;
        esac
    done <<EOF
$entries
EOF
    [ "$found" -eq 1 ] || die "archive does not contain an aster executable"

    mkdir "$tmp/unpack" || die "could not prepare extraction directory"
    tar -xzf "$archive" -C "$tmp/unpack" aster 2>/dev/null || tar -xzf "$archive" -C "$tmp/unpack" ./aster || die "could not extract aster"
    if [ -f "$tmp/unpack/aster" ] && [ ! -L "$tmp/unpack/aster" ]; then
        extracted="$tmp/unpack/aster"
    elif [ -f "$tmp/unpack/./aster" ] && [ ! -L "$tmp/unpack/./aster" ]; then
        extracted="$tmp/unpack/./aster"
    else
        die "archive did not contain a regular aster executable"
    fi
    install_binary "$extracted"
}

# 3. Explicit or bundled archive.
archive=""
if [ -n "${ASTER_ARCHIVE:-}" ]; then
    archive="$ASTER_ARCHIVE"
else
    for candidate in "$script_dir"/dist/aster-v*-macos-"$arch".tar.gz; do
        [ -f "$candidate" ] && archive="$candidate"
    done
fi
if [ -n "$archive" ]; then
    verify_and_extract "$archive"
    exit 0
fi

# 4. Fallback: build from source with cargo.
command -v cargo >/dev/null 2>&1 || die "no prebuilt archive found in ./dist for macos-$arch and cargo is not installed. Build on a machine with Rust 1.89+ or copy the bundled archive next to this script."
log "No bundled archive found for macos-$arch; building from source with cargo…"
(cd "$script_dir" && cargo build --release --locked) || die "cargo build failed"
source_bin="$script_dir/target/release/aster"
[ -f "$source_bin" ] || die "cargo build did not produce $source_bin"
install_binary "$source_bin"

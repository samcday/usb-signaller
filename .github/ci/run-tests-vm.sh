#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"

if [ -z "${KERNEL_TARBALL:-}" ]; then
    shopt -s nullglob
    kernel_tarballs=("$SCRIPT_DIR"/kernel-*.tar.zst)
    shopt -u nullglob

    if [ "${#kernel_tarballs[@]}" -gt 0 ]; then
        KERNEL_TARBALL="${kernel_tarballs[0]}"
    fi
fi

if [ -z "${KERNEL_TARBALL:-}" ] || [ ! -f "$KERNEL_TARBALL" ]; then
    printf 'ERROR: no kernel tarball found. Run .github/ci/build-kernel.sh first.\n' >&2
    exit 1
fi

STAGING="${KERNEL_STAGING:-${RUNNER_TEMP:-/tmp}/usb-signaller-kernel-runner}"
INIT_SCRIPT="$(mktemp "${RUNNER_TEMP:-/tmp}/usb-signaller-vm-init.XXXXXX.sh")"
VM_CARGO_HOME="$STAGING/cargo-home"
VM_CARGO_TARGET_DIR="$STAGING/target"

cleanup() {
    rm -f "$INIT_SCRIPT"
    rm -rf "$VM_CARGO_HOME" "$VM_CARGO_TARGET_DIR" 2>/dev/null || sudo rm -rf "$VM_CARGO_HOME" "$VM_CARGO_TARGET_DIR"
}
trap cleanup EXIT

rm -rf "$STAGING"
mkdir -p "$STAGING"
tar -I zstd -xf "$KERNEL_TARBALL" -C "$STAGING"

BZIMAGE="$STAGING/boot/bzImage"
if [ ! -f "$BZIMAGE" ]; then
    printf 'ERROR: kernel tarball does not contain boot/bzImage.\n' >&2
    exit 1
fi

HOST_PATH="${PATH:-/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin}"
HOST_CARGO_HOME="${CARGO_HOME:-${HOME:-/root}/.cargo}"
HOST_RUSTUP_HOME="${RUSTUP_HOME:-${HOME:-/root}/.rustup}"

cd "$REPO_DIR"
cargo fetch --locked

rm -rf "$VM_CARGO_HOME" "$VM_CARGO_TARGET_DIR"
mkdir -p "$VM_CARGO_HOME" "$VM_CARGO_TARGET_DIR"
for entry in registry git config config.toml; do
    if [ -e "$HOST_CARGO_HOME/$entry" ]; then
        cp -a "$HOST_CARGO_HOME/$entry" "$VM_CARGO_HOME/"
    fi
done

{
    printf '#!/bin/bash\n'
    printf 'set -euo pipefail\n'
    printf 'export REPO_DIR=%q\n' "$REPO_DIR"
    printf 'export HOME=/root\n'
    printf 'export PATH=%q\n' "$HOST_PATH"
    printf 'export RUSTUP_HOME=%q\n' "$HOST_RUSTUP_HOME"
    printf 'export CARGO_HOME=%q\n' "$VM_CARGO_HOME"
    printf 'export CARGO_NET_OFFLINE=true\n'
    printf 'export CARGO_TARGET_DIR=%q\n' "$VM_CARGO_TARGET_DIR"
    printf 'export CARGO_TERM_COLOR=%q\n' "${CARGO_TERM_COLOR:-always}"
    cat <<'EOF'

cd "$REPO_DIR"
exec ./scripts/run-tests
EOF
} > "$INIT_SCRIPT"
chmod +x "$INIT_SCRIPT"

vng \
    --run "$BZIMAGE" \
    --user root \
    --rw \
    --cpus "${VM_CPUS:-$(nproc 2>/dev/null || printf '4')}" \
    --memory "${VM_MEMORY:-4G}" \
    --exec "$INIT_SCRIPT"

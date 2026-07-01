#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

KERNEL_VERSION="${KERNEL_VERSION:-6.15.3}"
OUTPUT=""
WORK_DIR="${RUNNER_TEMP:-/tmp}/usb-signaller-kernel-build"
CONFIG="$SCRIPT_DIR/kernel.config"

while [ $# -gt 0 ]; do
    case "$1" in
        --kernel-version|-k)
            KERNEL_VERSION="$2"
            shift 2
            ;;
        --output|-o)
            OUTPUT="$2"
            shift 2
            ;;
        --work-dir|-w)
            WORK_DIR="$2"
            shift 2
            ;;
        --help|-h)
            printf 'Usage: %s [--kernel-version VERSION] [--output PATH] [--work-dir DIR]\n' "$0"
            exit 0
            ;;
        *)
            printf 'Unknown argument: %s\n' "$1" >&2
            exit 1
            ;;
    esac
done

KERNEL_MAJOR="${KERNEL_VERSION%%.*}"
: "${OUTPUT:=$SCRIPT_DIR/kernel-${KERNEL_VERSION}.tar.zst}"

mkdir -p "$WORK_DIR" "$(dirname "$OUTPUT")"

for cmd in bison flex gcc make tar vng wget zstd; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        printf 'ERROR: required command not found: %s\n' "$cmd" >&2
        exit 1
    fi
done

KERNEL_URL="https://cdn.kernel.org/pub/linux/kernel/v${KERNEL_MAJOR}.x/linux-${KERNEL_VERSION}.tar.xz"
KERNEL_TAR="$WORK_DIR/linux-${KERNEL_VERSION}.tar.xz"
KERNEL_SRC="$WORK_DIR/linux-${KERNEL_VERSION}"

printf 'Kernel version: %s\n' "$KERNEL_VERSION"
printf 'Config snippet: %s\n' "$CONFIG"
printf 'Working dir: %s\n' "$WORK_DIR"
printf 'Output: %s\n' "$OUTPUT"

if [ ! -d "$KERNEL_SRC" ]; then
    if [ ! -f "$KERNEL_TAR" ]; then
        wget -q --show-progress -O "$KERNEL_TAR" "$KERNEL_URL"
    fi
    tar xf "$KERNEL_TAR" -C "$WORK_DIR"
fi

cd "$KERNEL_SRC"
vng --build --config "$CONFIG" --force

missing=false
for sym in \
    CONFIGFS_FS \
    USB_DUMMY_HCD \
    USB_CONFIGFS \
    USB_CONFIGFS_F_FS \
    USB_CONFIGFS_NCM \
    USB_F_FS \
    USB_F_NCM \
    USB_GADGET \
    USB_LIBCOMPOSITE \
    USB_U_ETHER; do
    if ! grep -Eq "^CONFIG_${sym}=[ym]" .config; then
        printf 'MISSING: CONFIG_%s\n' "$sym"
        missing=true
    fi
done

if [ "$missing" = true ]; then
    printf 'ERROR: built kernel is missing required USB gadget config.\n' >&2
    exit 1
fi

STAGING="$WORK_DIR/staging"
rm -rf "$STAGING"
mkdir -p "$STAGING/lib/modules"

make modules_install INSTALL_MOD_PATH="$STAGING" >/dev/null

shopt -s nullglob
module_dirs=("$STAGING"/lib/modules/*)
shopt -u nullglob

if [ "${#module_dirs[@]}" -eq 0 ]; then
    printf 'ERROR: modules_install did not create a module directory.\n' >&2
    exit 1
fi

KERNEL_RELEASE="$(basename "${module_dirs[0]}")"

rm -f "$STAGING/lib/modules/$KERNEL_RELEASE/build"
rm -f "$STAGING/lib/modules/$KERNEL_RELEASE/source"

mkdir -p "$STAGING/boot"
cp arch/x86/boot/bzImage "$STAGING/boot/bzImage"

cat > "$STAGING/boot/kernel-info.txt" <<EOF
version=$KERNEL_RELEASE
base_version=$KERNEL_VERSION
config=.github/ci/kernel.config
EOF

missing=false
shopt -s globstar nullglob
for module in dummy_hcd libcomposite u_ether usb_f_fs usb_f_ncm; do
    matches=("$STAGING"/lib/modules/"$KERNEL_RELEASE"/**/"${module}.ko"*)
    if [ "${#matches[@]}" -eq 0 ]; then
        printf 'MISSING: %s.ko\n' "$module"
        missing=true
    fi
done
shopt -u globstar nullglob

if [ "$missing" = true ]; then
    printf 'ERROR: built kernel is missing required USB gadget modules.\n' >&2
    exit 1
fi

tar cf - -C "$STAGING" boot lib | zstd -12 -T0 -f -o "$OUTPUT"
printf 'Kernel tarball ready: %s\n' "$OUTPUT"

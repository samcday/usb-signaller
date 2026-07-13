#!/bin/sh

set -eu

REPO_DIR=$(cd "$(dirname "$0")/.." && pwd)
TEST_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/usb-signaller-network-test.XXXXXX")
trap 'rm -rf "$TEST_ROOT"' EXIT HUP INT TERM

BIN_DIR=$TEST_ROOT/bin
CONFIGFS=$TEST_ROOT/configfs
LOG=$TEST_ROOT/commands.log
mkdir -p "$BIN_DIR" \
    "$CONFIGFS/usb-signaller-developer/functions/ncm.usb0" \
    "$CONFIGFS/usb-signaller-tethering/functions/ncm.usb0" \
    "$TEST_ROOT/run"
printf '%s\n' ncm-test0 \
    > "$CONFIGFS/usb-signaller-developer/functions/ncm.usb0/ifname"
printf '%s\n' ncm-test0 \
    > "$CONFIGFS/usb-signaller-tethering/functions/ncm.usb0/ifname"

cat > "$BIN_DIR/nmcli" <<'EOF'
#!/bin/sh
printf 'nmcli' >> "$USB_SIGNALLER_TEST_LOG"
printf ' <%s>' "$@" >> "$USB_SIGNALLER_TEST_LOG"
printf '\n' >> "$USB_SIGNALLER_TEST_LOG"
EOF

cat > "$BIN_DIR/ip" <<'EOF'
#!/bin/sh
printf 'ip' >> "$USB_SIGNALLER_TEST_LOG"
printf ' <%s>' "$@" >> "$USB_SIGNALLER_TEST_LOG"
printf '\n' >> "$USB_SIGNALLER_TEST_LOG"
if [ "${1:-}" = -4 ]; then
    printf '7: ncm-test0 inet 172.16.42.1/24 scope global ncm-test0\n'
fi
EOF

cat > "$BIN_DIR/dnsmasq" <<'EOF'
#!/bin/sh
printf 'dnsmasq' >> "$USB_SIGNALLER_TEST_LOG"
printf ' <%s>' "$@" >> "$USB_SIGNALLER_TEST_LOG"
printf '\n' >> "$USB_SIGNALLER_TEST_LOG"
EOF
chmod +x "$BIN_DIR/nmcli" "$BIN_DIR/ip" "$BIN_DIR/dnsmasq"

export USB_SIGNALLER_CONFIGFS="$CONFIGFS"
export USB_SIGNALLER_TEST_LOG="$LOG"
export RUNTIME_DIRECTORY="$TEST_ROOT/run"
export NMCLI="$BIN_DIR/nmcli"
export IP="$BIN_DIR/ip"
export DNSMASQ="$BIN_DIR/dnsmasq"

DEVELOPER=$REPO_DIR/distro/scripts/usb-moded-developer-mode.sh
TETHERING=$REPO_DIR/distro/scripts/usb-moded-tethering-mode.sh
OPENRC_DEVELOPER=$REPO_DIR/distro/openrc/usb-moded-developer-mode.initd

sh "$DEVELOPER" up
sh "$DEVELOPER" verify
sh "$DEVELOPER" serve
sh "$DEVELOPER" down
sh "$TETHERING" up
sh "$TETHERING" down

grep -Fq '<save> <no>' "$LOG"
grep -Fq '<connection.uuid> <7c8f402a-5af2-4d63-a73a-9cb9f9b6c421>' "$LOG"
grep -Fq '<connection.uuid> <7c8f402a-5af2-4d63-a73a-9cb9f9b6c422>' "$LOG"
grep -Fq '<ipv4.addresses> <172.16.42.1/24>' "$LOG"
grep -Fq '<--interface=ncm-test0>' "$LOG"
grep -Fq '<--dhcp-option=option:router>' "$LOG"
grep -Fq '<--dhcp-option=option:dns-server>' "$LOG"

if grep -Fq '<connection> <delete> <USB Signaller' "$LOG"; then
    echo 'helper deleted a NetworkManager profile by display name' >&2
    exit 1
fi

grep -Fq 'command_args="serve"' "$OPENRC_DEVELOPER"
grep -Fq 'start_pre()' "$OPENRC_DEVELOPER"
grep -Fq 'start_post()' "$OPENRC_DEVELOPER"
grep -Fq 'stop_post()' "$OPENRC_DEVELOPER"

printf 'network helper tests passed\n'

#!/bin/sh
# Enable or disable USB NCM tethering through an owned NetworkManager profile.
# Copyright (c) Dylan Van Assche (2025-2026)

set -eu

CONFIGFS=${USB_SIGNALLER_CONFIGFS:-/sys/kernel/config/usb_gadget}
NMCLI=${NMCLI:-nmcli}
IP=${IP:-ip}

CONNECTION_UUID=${USB_SIGNALLER_CONNECTION_UUID:-7c8f402a-5af2-4d63-a73a-9cb9f9b6c422}
CONNECTION_NAME=${USB_SIGNALLER_CONNECTION_NAME:-USB Signaller Tethering}

find_iface() {
    for path in "$CONFIGFS"/usb-signaller-tethering/functions/ncm.*/ifname; do
        if [ -r "$path" ]; then
            IFS= read -r iface < "$path"
            if [ -n "$iface" ]; then
                printf '%s\n' "$iface"
                return 0
            fi
        fi
    done

    return 1
}

IFACE=${USB_SIGNALLER_IFACE:-$(find_iface || true)}
IFACE=${IFACE:-usb0}

connection_delete() {
    "$NMCLI" connection delete uuid "$CONNECTION_UUID" >/dev/null 2>&1 || true
}

up() {
    connection_delete
    "$NMCLI" connection add save no \
        type ethernet \
        ifname "$IFACE" \
        con-name "$CONNECTION_NAME" \
        connection.uuid "$CONNECTION_UUID" \
        connection.autoconnect no \
        ipv4.method shared \
        ipv4.never-default yes \
        ipv6.method disabled
    "$NMCLI" connection up uuid "$CONNECTION_UUID"
}

down() {
    "$NMCLI" connection down uuid "$CONNECTION_UUID" >/dev/null 2>&1 || true
    connection_delete
    "$IP" link set dev "$IFACE" down 2>/dev/null || true
}

case ${1:-} in
    up)
        up
        ;;
    down)
        down
        ;;
    *)
        echo "usage: $0 {up|down}" >&2
        exit 2
        ;;
esac

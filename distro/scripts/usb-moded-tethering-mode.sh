#!/bin/sh
# Enable/disable tethering USB mode by delegating network operations to NetworkManager.
# Dynamically generate NetworkManager connection because it is only available in the right USB mode.
#
# Copyright (c) Dylan Van Assche (2025-2026)
CONFIGFS="/sys/kernel/config/usb_gadget"
IFACE=$(cat "$CONFIGFS"/usb-signaller-tethering/functions/ncm.*/ifname 2>/dev/null)
IFACE=${IFACE:-"usb0"}
CONNECTION_NAME=$(cat "$CONFIGFS"/usb-signaller-tethering/configs/*/strings/0x409/configuration 2>/dev/null)
CONNECTION_NAME=${CONNECTION_NAME:-"Tethering Mode"}

set -e

up() {
    # Remove a stale transient profile left by an interrupted daemon.
    nmcli connection delete "$CONNECTION_NAME" >/dev/null 2>&1 || true

    # Bring interface and NetworkManager connection up
    nmcli connection add con-name "$CONNECTION_NAME" type ethernet \
        ifname "$IFACE" ipv4.method shared
    nmcli connection up "$CONNECTION_NAME"
}

down() {
    # Bring NetworkManager connection down
    nmcli connection down "$CONNECTION_NAME" >/dev/null 2>&1 || true
    nmcli connection delete "$CONNECTION_NAME" >/dev/null 2>&1 || true

    # NetworkManager leaves IP forwarding ON, set it back to disabled
    echo 0 > /proc/sys/net/ipv4/ip_forward

    # NetworkManager brings the interface up automatically,
    # but doesn't remove it when bringing down.
    ip link set dev "$IFACE" down 2>/dev/null || true
}

case $1 in
    up)
        up
        ;;
    down)
        down
        ;;
    *)
        echo "need an argument (up|down)"
        exit 0
        ;;
esac

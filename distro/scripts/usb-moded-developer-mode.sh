#!/bin/sh
# Enable/disable developer USB mode by delegating network operations to NetworkManager
# Dynamically generate NetworkManager connection because it is only available in the right USB mode
#
# Copyright (c) Dylan Van Assche (2025-2026)
CONFIGFS="/sys/kernel/config/usb_gadget"
IFACE=$(cat "$CONFIGFS"/usb-signaller-developer/functions/ncm.*/ifname 2>/dev/null)
IFACE=${IFACE:-"usb0"}
IP_ADDRESS_SERVER=172.16.42.1
IP_ADDRESS_CLIENT=172.16.42.2
CONNECTION_NAME=$(cat "$CONFIGFS"/usb-signaller-developer/configs/*/strings/0x409/configuration 2>/dev/null)
CONNECTION_NAME=${CONNECTION_NAME:-"Developer Mode"}

set -e

_start_unudhcpd() {
    if [ -d "/run/systemd" ]; then
        systemctl start unudhcpd@"$1"
    elif [ -d "/etc/rc.conf" ]; then
        rc-service unudhcpd."$1" start
    else
        echo "Cannot start unudhpcd!"
    fi
}

_stop_unudhcpd() {
    if [ -d "/run/systemd" ]; then
        systemctl stop unudhcpd@"$1"
    elif [ -d "/etc/rc.conf" ]; then
        rc-service unudhcpd."$1" stop
    else
        echo "Cannot stop unudhpcd!"
    fi
}

up() {
    # Remove a stale transient profile left by an interrupted daemon.
    nmcli connection delete "$CONNECTION_NAME" >/dev/null 2>&1 || true

    # Bring interface and NetworkManager connection up
    nmcli connection add con-name "$CONNECTION_NAME" type ethernet \
        ifname "$IFACE" ipv4.method manual ipv4.addresses "$IP_ADDRESS_SERVER"/16
    nmcli connection up "$CONNECTION_NAME"

    # Start DHCP server
    _start_unudhcpd "$IFACE"
}

down() {
    # Stop DHCP server
    _stop_unudhcpd "$IFACE"

    # Bring NetworkManager connection down
    nmcli connection down "$CONNECTION_NAME" >/dev/null 2>&1 || true
    nmcli connection delete "$CONNECTION_NAME" >/dev/null 2>&1 || true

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

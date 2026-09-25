#!/bin/sh
# Enable/disable developer USB mode by delegating network operations to NetworkManager
# Dynamically generate NetworkManager connection because it is only available in the right USB mode
#
# Copyright (c) Dylan Van Assche (2025-2026)
CONFIGFS="/sys/kernel/config/usb_gadget"

# usb-signaller describes the gadget it manages, for example one adopted
# from the initramfs, in this file. Without it, use its own gadget.
STATE_ENV="/run/usb-signaller/state.env"
if [ -r "$STATE_ENV" ]; then
    # shellcheck source=/dev/null
    . "$STATE_ENV"
fi
if [ "$USB_SIGNALLER_MODE" != "developer_mode" ]; then
    USB_SIGNALLER_CONNECTION_NAME=""
fi

IFACE=${USB_SIGNALLER_NCM_IFNAME:-$(cat "$CONFIGFS"/usb-signaller-developer/functions/ncm.*/ifname 2>/dev/null)}
IFACE=${IFACE:-"usb0"}
IP_ADDRESS_SERVER=172.16.42.1
IP_ADDRESS_CLIENT=172.16.42.2
CONNECTION_NAME=${USB_SIGNALLER_CONNECTION_NAME:-$(cat "$CONFIGFS"/usb-signaller-developer/configs/*/strings/0x409/configuration 2>/dev/null)}
CONNECTION_NAME=${CONNECTION_NAME:-"Developer Mode"}

_start_unudhcpd() {
    if [ -x "/usr/bin/systemctl" ]; then
        systemctl start unudhcpd@"$1"
    elif [ -f "/etc/rc.conf" ]; then
        rc-service unudhcpd."$1" start
    else
        echo "Cannot start unudhpcd!"
    fi
}

_stop_unudhcpd() {
    if [ -x "/usr/bin/systemctl" ]; then
        systemctl stop unudhcpd@"$1"
    elif [ -f "/etc/rc.conf" ]; then
        rc-service unudhcpd."$1" stop
    else
        echo "Cannot stop unudhpcd!"
    fi
}

up() {
    # Clean up possible left-over
    nmcli connection delete "$CONNECTION_NAME"

    # Bring interface and NetworkManager connection up without saving connection
    nmcli connection add con-name "$CONNECTION_NAME" type ethernet \
        ifname "$IFACE" ipv4.method manual ipv4.addresses "$IP_ADDRESS_SERVER"/16 \
	save no
    nmcli connection up "$CONNECTION_NAME"

    # Start DHCP server
    _start_unudhcpd "$IFACE"
}

down() {
    # Stop DHCP server
    _stop_unudhcpd "$IFACE"

    # Bring NetworkManager connection down
    nmcli connection down "$CONNECTION_NAME"
    nmcli connection delete "$CONNECTION_NAME"

    # NetworkManager brings the interface up automatically,
    # but doesn't remove it when bringing down.
    ifconfig "$IFACE" down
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

#!/bin/sh
# Enable/disable tethering USB mode by delegating network operations to NetworkManager.
# Dynamically generate NetworkManager connection because it is only available in the right USB mode.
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
if [ "$USB_SIGNALLER_MODE" != "tethering_mode" ]; then
    USB_SIGNALLER_CONNECTION_NAME=""
fi

IFACE=${USB_SIGNALLER_NCM_IFNAME:-$(cat "$CONFIGFS"/usb-signaller-tethering/functions/ncm.*/ifname 2>/dev/null)}
IFACE=${IFACE:-"usb0"}
CONNECTION_NAME=${USB_SIGNALLER_CONNECTION_NAME:-$(cat "$CONFIGFS"/usb-signaller-tethering/configs/*/strings/0x409/configuration 2>/dev/null)}
CONNECTION_NAME=${CONNECTION_NAME:-"Tethering Mode"}

up() {
    # Clean up possible left-over
    nmcli connection delete "$CONNECTION_NAME"

    # Bring interface and NetworkManager connection up without saving connection
    nmcli connection add con-name "$CONNECTION_NAME" type ethernet \
        ifname "$IFACE" ipv4.method shared save no
    nmcli connection up "$CONNECTION_NAME"
 
    # NetworkManager does not always turn IP forwarding ON, set it manually to be sure
    echo 1 > /proc/sys/net/ipv4/ip_forward
}

down() {
    # Bring NetworkManager connection down
    nmcli connection down "$CONNECTION_NAME"
    nmcli connection delete "$CONNECTION_NAME"

    # NetworkManager leaves IP forwarding ON, set it back to disabled
    echo 0 > /proc/sys/net/ipv4/ip_forward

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

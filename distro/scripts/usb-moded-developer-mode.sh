#!/bin/sh
# Configure a management-only USB NCM link for developer mode.
# Copyright (c) Dylan Van Assche (2025-2026)
#
# The phone always owns 172.16.42.1/24. dnsmasq leases an address to the host,
# but deliberately advertises neither a default route nor DNS so this cable
# cannot steal the host's Internet path during network debugging.

set -eu

CONFIGFS=${USB_SIGNALLER_CONFIGFS:-/sys/kernel/config/usb_gadget}
NMCLI=${NMCLI:-nmcli}
IP=${IP:-ip}
DNSMASQ=${DNSMASQ:-dnsmasq}
RUNTIME_DIRECTORY=${RUNTIME_DIRECTORY:-/run/usb-signaller}

CONNECTION_UUID=${USB_SIGNALLER_CONNECTION_UUID:-7c8f402a-5af2-4d63-a73a-9cb9f9b6c421}
CONNECTION_NAME=${USB_SIGNALLER_CONNECTION_NAME:-USB Signaller Developer Link}
IP_ADDRESS_SERVER=172.16.42.1
IP_PREFIX=24
DHCP_START=172.16.42.2
DHCP_END=172.16.42.20
DHCP_NETMASK=255.255.255.0

find_iface() {
    for path in "$CONFIGFS"/usb-signaller-developer/functions/ncm.*/ifname; do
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

link_ready() {
    "$IP" -4 -o address show dev "$IFACE" 2>/dev/null \
        | grep -Fq "inet $IP_ADDRESS_SERVER/$IP_PREFIX"
}

up() {
    # A fixed UUID makes ownership unambiguous and prevents profile buildup.
    connection_delete

    "$NMCLI" connection add save no \
        type ethernet \
        ifname "$IFACE" \
        con-name "$CONNECTION_NAME" \
        connection.uuid "$CONNECTION_UUID" \
        connection.autoconnect no \
        connection.mdns 2 \
        connection.llmnr 0 \
        ipv4.method manual \
        ipv4.addresses "$IP_ADDRESS_SERVER/$IP_PREFIX" \
        ipv4.never-default yes \
        ipv4.may-fail no \
        ipv6.method disabled
    "$NMCLI" connection up uuid "$CONNECTION_UUID"
}

serve() {
    mkdir -p "$RUNTIME_DIRECTORY"

    exec "$DNSMASQ" \
        --keep-in-foreground \
        --conf-file= \
        --interface="$IFACE" \
        --bind-dynamic \
        --port=0 \
        --dhcp-authoritative \
        --dhcp-range="$DHCP_START,$DHCP_END,$DHCP_NETMASK,1h" \
        --dhcp-option=option:router \
        --dhcp-option=option:dns-server \
        --dhcp-leasefile="$RUNTIME_DIRECTORY/developer.leases" \
        --pid-file="$RUNTIME_DIRECTORY/developer-dnsmasq.pid"
}

verify() {
    attempts=${USB_SIGNALLER_VERIFY_ATTEMPTS:-40}
    while [ "$attempts" -gt 0 ]; do
        if link_ready; then
            return 0
        fi
        attempts=$((attempts - 1))
        sleep 0.1
    done

    echo "Developer link $IFACE did not acquire $IP_ADDRESS_SERVER/$IP_PREFIX" >&2
    return 1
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
    serve)
        serve
        ;;
    verify)
        verify
        ;;
    down)
        down
        ;;
    *)
        echo "usage: $0 {up|serve|verify|down}" >&2
        exit 2
        ;;
esac

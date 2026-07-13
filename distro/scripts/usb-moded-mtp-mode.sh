#!/bin/sh
# Enable/disable MTP USB mode by delegating FunctionFS operations to uMTP-responder
#
# Copyright (c) Dylan Van Assche (2026)
TIMEOUT=${USB_SIGNALLER_MTP_TIMEOUT:-10s}

set -eu

service_action() {
    action=$1
    if [ -d /run/systemd/system ]; then
        systemctl "$action" umtprd
    elif [ -d /run/openrc ]; then
        rc-service umtprd "$action"
    else
        echo "Unsupported init system" >&2
        return 1
    fi
}

up() {
    echo "Starting MTP responder"
    service_action start

    # Wait for FunctionFS endpoints before usb-signaller binds the gadget.
    # The single-quoted loop is intentionally evaluated by the child shell.
    # shellcheck disable=SC2016
    timeout "$TIMEOUT" sh -c \
        'while [ "$(find /dev/mtp -maxdepth 1 -name "ep*" -print 2>/dev/null | wc -l)" -le 1 ]; do sleep 1; done'
}

down() {
    echo "Stopping MTP responder"
    service_action stop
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

# usb-signaller

Next Generation implementation of [usb-moded](https://github.com/sailfishos/usb-moded) aimed at mainline Linux Mobile devices only.
usb-signaller has a usb-moded compatible DBus interface, but is reimplemented in Rust and focuses soley on Linux mainline kernels instead of Android kernels.

## Roadmap

- [x] Support gadget initialization, do not rely on initramfs or scripts to configure the gadget before running the daemon.
- [x] Transactional switching between modes and gadgets for increased stability and reliability.
- [x] Improve launching of external services, independent from the init system.
- [x] Clear logging
- [x] Handle missing kernel drivers such as chargers, including false prompts.
- [x] Should not depend on a specific node like usb-moded does (`/sys/class/power_supply/usb`)
- [x] USB role switching support
- [x] Universal cable detection for kernel-negotiated Type-C dual-role ports

## Build

```
cargo build
```

## Test

```
./scripts/run-tests
```

The test script requires sudo and a kernel with ConfigFS, libcomposite, and dummy_hcd.

## Distro integration

usb-signaller will call userspace services when configuring USB gadgets
to enable specific functionality such as tethering or MTP. The following
services will be started and stopped when enabling/disabling a gadget:

- **Developer**: `usb-moded-developer-mode`
- **Tethering**: `usb-moded-tethering-mode`
- **MTP**: `usb-moded-mtp-mode`

These scripts can be found in [distro](./distro), but might need to be adjusted
depending on the distro. The included ones are tailored for postmarketOS.

usb-signaller will detect at runtime which init system is used,
the following init systems are supported:

- systemd
- OpenRC

### Automatic dual-role policy

On a Type-C dual-role port, the kernel Type-C stack must remain the authority
for cable and role negotiation. usb-signaller can observe that result and
automatically activate a gadget only when all of these are true:

- a Type-C partner is present;
- the Type-C data role is `device`;
- the matching USB controller role is also `device`.

When the negotiated role is `host`, or the cable is removed, usb-signaller
withdraws only gadgets it owns. It does not force the controller role as part
of automatic policy, since doing that cannot negotiate Type-C power or make a
host port source VBUS.

Automatic policy is opt-in. Set `USB_SIGNALLER_AUTO_MODE` to the gadget mode
that should be activated for a negotiated device role. For example, a systemd
installation can use `/etc/usb-signaller.conf` to expose a management-only NCM
link:

```sh
USB_SIGNALLER_AUTO_MODE=developer_mode
```

Example developer and tethering policies are included under `distro/`.

Developer mode assigns the device `172.16.42.1/24` and leases an address to
the USB host without advertising a default route or DNS. While that management
link is active, the systemd integration holds a sleep inhibitor so a remote
debug session is not lost to suspend. Tethering mode remains a separate,
explicit policy.

Supported automatic modes are `developer_mode`, `tethering_mode`,
`charging_only`, and `mtp_ffs_mode`. Automatic discovery currently requires
exactly one Type-C port and one USB role switch. Repeated sysfs observations
are used so that partner and controller changes can settle before a gadget is
bound.

## DBus API

The same DBus API as [usb-moded](https://github.com/sailfishos/usb-moded) is used in usb-signaller.
The DBus API config file can be found [here](./com.meego.usb_moded.conf).

## License

Available under the [GPLv3 license](./LICENSE).<br>
Copyright (c) by usb-signaller Authors (2026)

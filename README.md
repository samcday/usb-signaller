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
- [x] Universal cable detection through the `typec` subsystem

## Build

The following dependencies must be installed:

- `eudev-dev` OR systemd's udev: USB event monitoring

```
cargo build
```

## Formatting

This codebase is formatted using `rustfmt` and `clippy`, you can run them as followed:

```
cargo fmt
cargo clippy
```

## Test

```
cargo test
```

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

## Configuration

usb-signaller reads a TOML file to allow configuring several options, divided in sections.
usb-signaller complies with [UAPI 6](https://uapi-group.org/specifications/specs/configuration_files_specification/)
allowing distros to provide a sane default but also users to change that default.

### Section main

- **default_mode** (String): defines which USB mode must be applied on startup, for example: `developer_mode`.

### Section mass\_storage

- **storage\_path** (String): path to the image to serve, for example: `/data/myimage.iso`

## USB modes

The following USB modes are available:

- `charging_only`: no USB gadget is active, only charging is possible.
- `developer_mode`: USB NCM ethernet gadget is active, only local IP traffic is allowed such SSHing into a device.
- `tethering_mode`: USB NCM ethernet gadget is active, internet access from the device is shared.
- `mtp_mode`: FunctionFS gadget is active, MTP daemon allows to exchange data over [Media Transfer Protocol](https://en.wikipedia.org/wiki/Media_Transfer_Protocol).
- `mass_storage_mode`: Mass Storage gadget is active, device acts as a storage device.
- `cdrom_mode`: Mass Storage gadget is active, device acts as an inserted CD-ROM.
- `accessory`: FunctionFS gadget is active, [Android Open Accessory](https://source.android.com/docs/core/interaction/accessories/protocol) ID vendor and product is advertised.

## DBus API

The same DBus API as [usb-moded](https://github.com/sailfishos/usb-moded) is used in usb-signaller.
The DBus API config file can be found [here](./com.meego.usb_moded.conf).
Only a subset of the actual DBus API is implemented, enough to allow users to switch between modes.

## License

Available under the [GPLv3 license](./LICENSE).<br>
Copyright (c) by usb-signaller Authors (2026)

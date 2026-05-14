# usb-signaller

Next Generation implementation of [usb-moded](https://github.com/sailfishos/usb-moded) aimed at mainline Linux Mobile devices only.
usb-signaller has a usb-moded compatible DBus interface, but is reimplemented in Rust and focuses soley on Linux mainline kernels instead of Android kernels.

## Roadmap

- [x] Support gadget initialization, do not rely on initramfs or scripts to configure the gadget before running the daemon.
- [x] Transactional switching between modes and gadgets for increased stability and reliability.
- [] Improve launching of external services, independent from the init system.
- [x] Clear logging
- [] USB role switching support
- [x] Handle missing kernel drivers such as chargers, including false prompts.
- [x] Should not depend on a specific node like usb-moded does (`/sys/class/power_supply/usb`)

## Build

```
cargo build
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

Since these userspace services heavily depend on the distro,
the scripts are not included here, an example can be found at 
[postmarketOS](https://gitlab.postmarketos.org/postmarketOS/pmaports/-/tree/main/main/postmarketos-usb-moded)
in the `postmarketos-usb-moded` package.

usb-signaller will detect at runtime which init system is used,
the following init systems are supported:

- systemd
- OpenRC

## License

Available under the [GPLv3 license](./LICENSE).<br>
Copyright (c) by usb-signaller Authors (2026)

# usb-moded-ng

Next Generation implementation of [usb-moded](https://github.com/sailfishos/usb-moded) aimed at mainline Linux Mobile devices only.
usb-moded-ng has a compatible DBus interface, but is reimplemented in Rust and focuses soley on Linux mainline kernels instead of Android kernels.

## Roadmap

- [] Support gadget initialization, do not rely on initramfs or scripts to configure the gadget before running the daemon.
- [] Transactional switching between modes and gadgets for increased stability and reliability.
- [] Configure possible modes via config files.
- [] Improve launching of external services, independent from the init system.
- [] Clear logging
- [] USB role switching support
- [] Handle missing kernel drivers such as chargers, including false prompts.
- [] Should not depend on a specific node like usb-moded does (`/sys/class/power_supply/usb`)

## Build

```
cargo build
```

## License

Available under the [GPLv3 license](./LICENSE).<br>
Copyright (c) by usb-moded-ng Authors (2026)

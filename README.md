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

These tests need neither root nor USB hardware: kernel interfaces are read
from temporary directory trees, and configfs changes run against a fake that
follows the kernel's rules. Tests that need `libcomposite` and `dummy_hcd` are
ignored by default; `./scripts/run-tests` runs them as well.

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

Files are searched in `/usr/lib` (distro defaults), `/run` (runtime configuration,
for example written by an initramfs) and `/etc` (administrator), in increasing
order of precedence, and read in this order:

1. The main file `usb-signaller/usb-signaller.toml`. Only the one with the
   highest precedence is read: `/etc/usb-signaller/usb-signaller.toml` hides the
   one in `/usr/lib`.
2. Drop-ins `usb-signaller/usb-signaller.toml.d/*.toml` from all three
   directories, sorted by file name. A drop-in replaces a lower precedence
   drop-in with the same file name; a symlink to `/dev/null` masks it.
3. Drop-ins `usb-signaller.d/*.toml`, with the same rules.

Settings from later files override earlier ones key by key: a file that does
not set a key never resets it. The configuration is read once at startup;
restart usb-signaller to apply changes. Without any configuration file,
usb-signaller runs with defaults.

If any file cannot be read or parsed, or contains an invalid value, the whole
configuration is considered broken: usb-signaller logs the file and the error,
ignores every file and does not apply a default mode.

`usb-signaller --print-config` prints the merged configuration with the file
that set each key and exits without touching D-Bus or USB. It exits with status
1 if the configuration is broken.

### Section main

- **default_mode** (String): defines which USB mode must be applied on startup, for example: `developer_mode`.
  Must be one of the USB modes below.
- **foreign_gadgets** (String): what to do with a bound configfs gadget that
  usb-signaller did not create (its directory does not start with
  `usb-signaller-`) and that is not declared in a `[gadget.<dir>]` section:
  - `replace` (default): disable and remove it when switching modes, as before.
  - `preserve`: never touch it. Mode switches fail while it holds the UDC and
    it is left alone on shutdown.

### Section gadget.\<dir\>

Declares a configfs gadget that someone else created, for example an
initramfs whose gadget serves the root filesystem. `<dir>` is the directory
name under `/sys/kernel/config/usb_gadget/`. usb-signaller never disables,
removes or replaces a declared gadget:

- `set_mode` fails with `UDC <udc> is held by declared gadget <dir>; not
  replacing it` while the gadget holds the UDC, and no USB role is written.
- On shutdown the gadget is left untouched.
- Switching to host role only removes gadgets usb-signaller created.
- `host_mode` is refused while a declared gadget with pinned functions is bound.

Keys:

- **pinned_functions** (list of strings): functions of the gadget, as
  `<driver>.<instance>` (for example `ffs.smoo` or `acm.GS0`), that must stay
  linked and bound. Pins from all files are combined: a later file can add
  pins but never remove one. Mask the file that added a pin (a same-named
  symlink to `/dev/null`) to drop it.
- **adopt** (boolean, default `false`), **config** (string),
  **keep_identity** (boolean, default `true`) and **allowed_modes** (list of
  USB modes, combined across files by keeping only modes every file allows)
  are reserved for managing a declared gadget in place. They are validated,
  but a declared gadget is currently only protected.

An empty `[gadget.<dir>]` section declares the gadget without pins. Any other
key in this section, an invalid function or mode name, or a directory name
starting with `usb-signaller-` makes the configuration broken.

While the configuration is broken, nothing is declared and every gadget
usb-signaller does not own is preserved, whatever `foreign_gadgets` says.
`host_mode` is refused while such a gadget is bound.

Example, written at boot by an initramfs to
`/run/usb-signaller/usb-signaller.toml.d/50-console.toml`:

```toml
[gadget.g1]
pinned_functions = ["acm.GS0"]
```

### Section mass\_storage

- **storage\_path** (String): path to the image to serve, for example: `/data/myimage.iso`

## USB modes

The following USB modes are available:

- `charging_only`: no USB gadget is active, only charging is possible.
- `developer_mode`: USB NCM ethernet gadget is active, only local IP traffic is allowed such SSHing into a device.
- `tethering_mode`: USB NCM ethernet gadget is active, internet access from the device is shared.
- `mtp_ffs_mode`: FunctionFS gadget is active, MTP daemon allows to exchange data over [Media Transfer Protocol](https://en.wikipedia.org/wiki/Media_Transfer_Protocol).
- `mass_storage_mode`: Mass Storage gadget is active, device acts as a storage device.
- `cdrom_mode`: Mass Storage gadget is active, device acts as an inserted CD-ROM.
- `aoa_ffs_mode`: FunctionFS gadget is active, [Android Open Accessory](https://source.android.com/docs/core/interaction/accessories/protocol) ID vendor and product is advertised.
- `host_mode`: the USB role switch is put in host role, the device acts as USB host.

## DBus API

The same DBus API as [usb-moded](https://github.com/sailfishos/usb-moded) is used in usb-signaller.
The DBus API config file can be found [here](./com.meego.usb_moded.conf).
Only a subset of the actual DBus API is implemented, enough to allow users to switch between modes.

## License

Available under the [GPLv3 license](./LICENSE).<br>
Copyright (c) by usb-signaller Authors (2026)

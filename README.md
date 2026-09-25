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
  - `preserve`: never touch it. Mode switches fail while it holds the UDC,
    `host_mode` is refused (host role would unbind it) and not offered by
    `get_modes`, and it is left alone on shutdown.

### Section gadget.\<dir\>

Declares a configfs gadget that someone else created, for example an
initramfs whose gadget serves the root filesystem. `<dir>` is the directory
name under `/sys/kernel/config/usb_gadget/`. See
[Declared and adopted gadgets](#declared-and-adopted-gadgets) for what
usb-signaller does with it.

Keys:

- **pinned_functions** (list of strings): functions of the gadget, as
  `<driver>.<instance>` (for example `ffs.smoo` or `acm.GS0`), that must stay
  linked and bound.
- **adopt** (boolean, default `false`): manage the gadget in place while it
  stays bound, instead of only protecting it.
- **config** (string): the configuration directory to manage, for example
  `c.1`. Only needed when the gadget has more than one configuration.
- **keep_identity** (boolean, default `true`): never write the gadget's
  vendor and product IDs, `bcdDevice`, device class or strings. Only `true`
  is supported so far: an adopted gadget with `keep_identity = false` is not
  adopted, only protected.
- **allowed_modes** (list of USB modes): the modes an adopted gadget may be
  switched to. `get_modes` offers only these.

Merge rules across files:

- `pinned_functions`: the union. A later file can add pins but never remove
  one. Mask the file that added a pin (a same-named symlink to `/dev/null`) to
  drop it.
- `allowed_modes`: the intersection of every file that sets it.
- `adopt`, `config`, `keep_identity`: the last file that sets the key wins.

An empty `[gadget.<dir>]` section declares the gadget without pins. Any other
key in this section, an invalid function or mode name, or a directory name
starting with `usb-signaller-` makes the configuration broken.

While the configuration is broken, nothing is declared or adopted and every
gadget usb-signaller does not own is preserved, whatever `foreign_gadgets`
says. `host_mode` is refused while such a gadget is bound.

### Section mass\_storage

- **storage\_path** (String): path to the image to serve, for example: `/data/myimage.iso`

## Declared and adopted gadgets

Some systems bind a gadget before usb-signaller starts, and need parts of it
to stay: an initramfs may serve the root filesystem over a FunctionFS
function, or keep a serial console on `acm.GS0`. Declare such a gadget in a
`[gadget.<dir>]` section, typically from the initramfs, in
`/run/usb-signaller/usb-signaller.toml.d/`:

```toml
# /run/usb-signaller/usb-signaller.toml.d/50-console.toml
[gadget.g1]
adopt = true
pinned_functions = ["acm.GS0"]
```

A **declared** gadget is never disabled, removed or replaced:

- `set_mode` fails with `UDC <udc> is held by declared gadget <dir>; not
  replacing it` while the gadget holds the UDC, and no USB role is written.
- On shutdown the gadget is left untouched.
- Switching to host role only removes gadgets usb-signaller created.
- `host_mode` is refused while a declared gadget with pinned functions is bound.
- While its UDC is away, for example during a switch to host role, the gadget
  keeps its UDC attribute and the kernel binds it again when the UDC returns.
  Meanwhile `set_mode` fails with `declared gadget <dir> waits for UDC <udc>
  to return; not replacing it`, and no USB role is written that would bring
  the UDC back early.

With `adopt = true`, a declared gadget is **adopted** instead: usb-signaller
manages its modes in place, next to the pinned functions. At startup, and
before every mode switch, a bound gadget is adopted when:

- its UDC attribute names the UDC it is bound to;
- it has one configuration, or `config` names one;
- it has at least one pinned function, and every pin exists, is linked in that
  configuration (link names may differ from function names) and, for a
  FunctionFS pin, reads `ready` as 1. Kernels before 6.9 have no `ready`
  attribute; a bound pin then counts as ready.

Otherwise it stays declared, and usb-signaller logs why it is not adopted.
Adopting does not touch the gadget or the bus.

The mode of an adopted gadget is read from the functions linked next to the
pins: none is `charging_only`, `ncm.usb0` is `developer_mode` (or
`tethering_mode`, if that was the last mode set). When the links match the
composition of the mode that `state.env` records for the same gadget and
configuration, that mode is used instead: with `ncm.usb0` pinned, for
example, `charging_only`, `developer_mode` and `tethering_mode` link the same
functions. While any other function
that is neither pinned nor one of usb-signaller's own (`ncm.usb0`, `ffs.mtp`,
`ffs.accessory`, `mass_storage.0`) is linked, mode switches are refused.

A mode switch on an adopted gadget:

1. **Prepare**, while the gadget is still bound: create the new function
   directories and stop the old mode's service.
2. **Unbind, relink, bind**, on a dedicated thread that only makes system
   calls on files opened beforehand. Pins are never unlinked. If the new
   composition does not bind, the previous one is restored, and if that fails
   too only the pins are linked, retried until the gadget is bound again.
3. **Finish**, bound again: remove the functions that left and start the new
   mode's service.

If the functions do not change, for example between `developer_mode` and
`tethering_mode`, or when the initramfs already linked `ncm.usb0` for a
`developer_mode` default, nothing in configfs is written and the gadget stays
bound: only the services change. Pinned functions, the gadget, its
configurations and its identity are never removed or written.

While a gadget is adopted:

- Only `charging_only`, `developer_mode` and `tethering_mode` are supported.
  Other modes, including `host_mode`, fail with `<mode> is not supported while
  gadget <dir> is adopted`, and nothing is touched.
- No USB role is written. While the gadget's UDC is away (host role), it stays
  adopted and mode switches fail with `adopted gadget <dir> waits for UDC
  <udc> to return; not switching modes` until the kernel has bound it again.
- Stopping or restarting usb-signaller writes nothing to the gadget, also
  while its UDC is away, and leaves the mode's service running; the next
  instance adopts it again.
- usb-signaller locks its memory (`mlockall`) for the rest of its life, so it
  never waits for the root filesystem while the gadget is unbound. If memory
  cannot be locked, the gadget is not adopted, only protected.
- `/run/usb-signaller/state.env` names the gadget, configuration, mode, NCM
  interface and connection name. The developer and tethering scripts read it
  to find the interface; it is removed before usb-signaller switches one of
  its own gadgets.

Future work: MTP, mass storage and CD-ROM on adopted gadgets, writing the
identity when `keep_identity = false`, a watchdog that binds an adopted gadget
again after an unexpected unbind, and adopting a gadget that is bound after
usb-signaller started (today it is adopted at the next mode switch).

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

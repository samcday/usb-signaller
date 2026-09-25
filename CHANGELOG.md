# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

### Added
- `--print-config` prints the merged configuration and the file that set each key.
- `[gadget.<dir>]` sections declare gadgets created by someone else, for example an initramfs.
  usb-signaller never disables, removes or replaces a declared gadget, and refuses `host_mode`
  while a declared gadget with `pinned_functions` is bound.
- `[main] foreign_gadgets = "preserve"` leaves every gadget usb-signaller did not create alone.
  The default, `"replace"`, keeps the previous behaviour.
- `[gadget.<dir>] adopt = true` adopts a declared gadget: usb-signaller switches between
  `charging_only`, `developer_mode` and `tethering_mode` by linking its own functions next to
  the pinned ones, in place, without ever unlinking a pin. Adopting touches nothing; a switch
  unbinds and rebinds the gadget once, from a memory-locked thread, and always leaves it bound.
  Switching between developer and tethering mode, or to the mode already composed, writes
  nothing to configfs. Other modes are refused while a gadget is adopted.
- `[gadget.<dir>]` keys `config` and `allowed_modes` select the configuration to manage and
  restrict the modes offered for an adopted gadget.
- `/run/usb-signaller/state.env` describes the gadget of the current mode; the developer and
  tethering scripts use it to find the network interface.
- A declared or adopted gadget whose UDC is away, for example during a switch to host role,
  keeps its UDC attribute and is bound again by the kernel when the UDC returns. Until then
  usb-signaller keeps it adopted, refuses mode switches and writes no USB role.

### Changed
- Paths to configfs, sysfs and procfs are no longer hard-coded, so tests can run against a
  directory tree. Configfs changes can be tested against a fake that follows the kernel's
  rules.
- Mode switches run one at a time: D-Bus calls, the default mode at startup and the cleanup on
  SIGTERM share one lock, and D-Bus calls are no longer handled in parallel tasks.
- Configuration is read once at startup instead of on every use.
- The runtime uses two worker threads and at most four blocking threads.
- `libc` is a new dependency.
- Configuration is searched in `/run` instead of `/var/run`, as UAPI.6 specifies.
- A missing configuration is no longer an error: defaults are used.
- A broken configuration file (unreadable, unparseable or with an invalid value) is reported
  with its path, and no value from any file is used. Gadgets usb-signaller did not create are
  then preserved.
- Unknown keys under `[main]`, for example a misspelt `foreign_gadgets`, are still ignored but
  reported, and listed by `--print-config`.

### Fixed
- Mode switches no longer fail on systems without a device tree: the serial number falls back
  to `usb-signaller`.
- `set_mode` returns an error when the new gadget cannot be enabled or its service cannot be
  started, instead of reporting the requested mode. The same applies to leaving netboot mode
  and to a failed switch to host role.
- `aoa_ffs_mode` is refused before the current gadget is touched: its gadget was created but
  never enabled.
- SIGTERM and SIGINT are handled from the start: a stop or restart while the default mode is
  being applied waits for it instead of killing usb-signaller halfway through.
- One gadget that cannot be parsed no longer makes loading the UDC fail, and a gadget without
  a linked function no longer crashes usb-signaller. The bound gadget is found through the
  UDC's `function` attribute.
- Switching to host role only removes gadgets usb-signaller created, and one failure no longer
  stops the cleanup.
- A later configuration file that contains a section without a key no longer resets that key,
  for example `default_mode`.

## [0.4.2] - 2026-07-30

### Fixed
- Init system detection in distro scripts for developer and mtp modes.

## [0.4.1] - 2026-07-28

### Fixed
- Fallback to UDC when URS is present but 'role' property is missing.
- Scripts stability improvements.
- Handle race-condition when kernel auto-switches to host mode.

## [0.4.0] - 2026-07-25

### Added
- Cable detection through the `typec` subsystem via udev events.
- Depend on libcomposite in systemd service.
- Configuration file is now read at startup.
- Default USB mode can be applied at startup.
- Mass storage and CD-ROM modes are added to serve an image.

### Changed
- CI is now performed in multiple jobs.
- Rust crate features disabled which are not needed.
- `zbus` is now used instead of `dbus-crossroads` for DBus.
- Distro scripts names are now using `usb-signaller-` instead of `usb-moded-`.
- Clean up gadget when shutting down.
- Do not save NetworkManager connections to disk.

### Fixed
- Enable gadget without host connected.

## [0.3.1] - 2026-07-16

### Added
- Specify license in Cargo.toml.
- Check code formatting in CI.
- Helper script for running tests.

### Fixed
- Binary path of rc-service.
- Test fixes.
- Ignore double mount/umount requests.
- Clean up properly all gadgets on failure.
- Unplugged cable does not block switching gadgets anymore.

## [0.3.0] - 2026-06-29

### Added
- USB Role Switcher support to enable host mode functionality.
- CI/CD using Forgejo Actions.

### Changed
- Move mounting functions from udc to sysfs.
- Move service control from udc to service.
- Updated distro scripts.
- Applied Clippy to the codebase to improve code styling.

### Fixed
- OpenRC userspace services did not start since /run/systemd is also present in OpenRC.

## [0.2.0] - 2026-05-14

### Added
- OpenRC support
- Distro integration instructions
- Fallback to Charging if enabling gadget failed
- DBus policy configuration
- Status checks for userspace services and FunctionFS

### Fixed
- Name of the project in the README
- Log error instead of unwrapping to avoid crashes

## [0.1.0] - 2026-05-13

Initial release.

<!-- links to diffs between releases -->
[0.1.0]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/bfdf785bc7ed4b347765f0e3dba175dbc9117fba...0.1.0
[0.2.0]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/0.1.0...0.2.0
[0.3.0]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/0.2.0...0.3.0
[0.3.1]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/0.3.0...0.3.1
[0.4.0]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/0.3.1...0.4.0
[0.4.1]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/0.4.0...0.4.1
[0.4.2]: https://codeberg.org/DylanVanAssche/usb-signaller/compare/0.4.1...0.4.2

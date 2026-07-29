# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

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

# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Key events passed to egui not being agnostic to the xkbcommon layout.
- Remaps no longer accept modifiers in any shape or form.
- Remaps are now enforced as one-to-one. Duplicate destinations or source keys are removed.
- Resolutions not being clamped to 16384.

### Added

- The `cursor-free` and `cursor-grabbed` events where added.
- The `world`, and `no-world` hermes states where added.

### Removed

- `in-game`, `in-gui`, `paused`, `no-world` states.

## [v0.2.0]

### Added

- Basic visual editor property inspection.

## Fixed

- Fix not immediately propagating host size to guest.
- XDG Portal dbus linking in nix packages.
- Fixed `unless-held` and `when-held` only using the raw evdev key instead of the "effective" remapped key.

### Changed

- Reduced logging verbosity.

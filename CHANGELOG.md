# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Added support for `.cur` and xcursor data file overrides for cursor shapes.
- Mirror colour-keying with tolerance. They are added with the `key` child:
```kdl
mirror "keyed-mirror" {
    src // ...
    dst // ...

    /// replace this Red with Transparency
    key "#AA0000"
    /// replace this Red with Green
    key "#BB0000" "#00AA00"
    /// replace colours close to this Blue with Pink
    key "#0000AA" "#AA00AA" tolerance=100
}
```
- Mirror colour keys to the visual editor.
- Text component position to visual editor.
- Rectangle outlines around Mirrors in visual editor.

### Fixed

- Fixed re-premultiplying xcursor image data.

### Changed

- Rewrite of the visual editor's property panel.

## [v0.4.0]

### Added

- Text components with rich (color, bold, italic) spans.
- Added `cursor-config`.

### Removed 

- The `cursor-icon`, `cursor-theme`, and `cursor-size` parameters from `theme`. 
To migrate, add a `cursor-theme` block:

```diff
- theme background="#1e1e2e" cursor-theme="Adwaita" cursor-icon="crosshair" cursor-size=24
+ theme background="#1e1e2e"

+ cursor-theme name="Adwaita" size=24 { * "crosshair" }
```
- Removed an old broken geometry injection hack and replaced with the xkb shim.

### Fixed

- Two different kind of Position Anchor comboboxes in visual editor having overlapping ID salt.
- Fixed incorrectly bundling the sans font instead of the Mono font.
- Fixed not reading `XCURSOR_THEME` and `XCURSOR_SIZE` before falling back in cursor loading.
- Fixed not bounding cursor-icon size.
- Fixed not rejecting empty cursor theme / icon strings.
- Fixed not tracking the guest's requested cursor shape.
- Fixed Ninjabrain Bot failing to read keyboard under xwayland because libxkbcommon. This is done
  with a small `.so` shim that removes the failing geometry mask from libuiohook's XkbGetKeyboard
  call.

### Changed

- Rewritten presentation code to use Smithay elements rather than juggling raw Gles textures.
- Binding wayland socket is now done with a `spyglass-` name prefix.

## [v0.3.0]

### Fixed

- Key events passed to egui not being agnostic to the xkbcommon layout.
- Remaps no longer accept modifiers in any shape or form.
- Remaps are now enforced as one-to-one. Duplicate destinations or source keys are removed.
- Resolutions not being clamped to 16384.
- Restore modifiers when new xkb remap is loaded.
- Remap destinations are blocked to comply with rule `A.10.1`.
  For example, if you have `#!kdl remap "x" "y"`, pressing "y" on your keyboard will be disabled, because the game input "y" can only have one key (which x has been remapped to).

### Added

- Added the `cursor-free` and `cursor-grabbed` states.
- Added the `world` Hermes state.

### Removed

- `in-game`, `in-gui`, `paused` states.
- Removed the `on "world-join"` and `on "world-leave"` events.

## [v0.2.0]

### Added

- Basic visual editor property inspection.

## Fixed

- Fix not immediately propagating host size to guest.
- XDG Portal dbus linking in nix packages.
- Fixed `unless-held` and `when-held` only using the raw evdev key instead of the "effective" remapped key.

### Changed

- Reduced logging verbosity.

# Miscellaneous Top-level Options

## XWayland-Satellite

Spyglass requires [xwayland-satellite](https://github.com/Supreeeme/xwayland-satellite). Read [installation](./installation). 

If it's not in your `$PATH` you may pass a custom location:

```kdl title="~/.config/spyglass/config.kdl"
xwayland-satellite "/nix/store/...-xwayland-satellite-0.8.3/bin/xwayland-satellite"

// top level ...
```

## Tearing

Enable tearing hint, which [requires host support](https://wayland.app/protocols/tearing-control-v1#compositor-support).

```kdl title="~/.config/spyglass/config.kdl"
tearing

// top level ...
```

## Debug

Enable a debug window.

```kdl title="~/.config/spyglass/config.kdl"
debug

// top level ...
```

## Cursor

You may change the cursor theme.
A theme icon can be overridden with another.

Modern Minecraft uses a variety of cursor icons so you may want to only override the default pointer.

```kdl title="~/.config/spyglass/config.kdl"
cursor-theme name="Adwaita" size=24 {
    // replace the default icon with the Adwaita crosshair
    default "crosshair"

    // replace every icon with the Adwaita crosshair
    * "crosshair"
}
```

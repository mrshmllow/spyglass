# Top-level Options

## Cursor

You may change the cursor theme.
Omitting `name` or `size` will fallback to `$XCURSOR_THEME` and `$XCURSOR_SIZE`.
Any pointer shape can be overridden with another, or with a cursor data file.
Valid cursor data types exclusively include:

- Windows `.cur` files.
- Xcursor data file, aka `Xcursor data version 1.0`.

Modern Minecraft uses a variety of pointer shapes (hovering buttons, links, etc) so you may want to only override the default pointer.

!!! note

    While `XDG_SESSION_TYPE=x11`, Spyglass can't track the variety of shapes Minecraft 1.21.9+ uses while under X11.
    Spyglass will always use `default` or the wildcard `*` in this case.

    This is because X11 sends a *image* for the cursor instead of a shape name.

    While it is technically possible for Spyglass to create a proxy xcursor theme and query `xfixes`,
    this is more complexity than it's worth.

    You should switch to `XDG_SESSION_TYPE=wayland` if the static `default` cursor shape bothers you.

!!! tip

    You can use an app like https://github.com/morphx666/xcursor-viewer to see what
    names are valid in your cursor theme.

```kdl title="~/.config/spyglass/config.kdl"
cursor-theme name="Adwaita" size=24 {
    // replace the default shape with the Adwaita crosshair
    default "crosshair"

    // replace the pointer shape with xcursor data.
    pointer "/home/user/.config/spyglass/xcursor-data"
}
```

```kdl title="~/.config/spyglass/config.kdl"
// replace every shape with the Adwaita crosshair
cursor-theme name="Adwaita" {
    * "crosshair"
}
```

```kdl title="~/.config/spyglass/config.kdl"
// replace every shape with a windows .cur file.
cursor-theme {
    * "/home/user/.config/spyglass/cursor.cur"
}
```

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


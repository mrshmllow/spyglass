# Top-level Options

## Cursor

You may change the cursor theme. Any pointer shape can be overridden with another.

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
    // replace the default icon with the Adwaita crosshair
    default "crosshair"

    // replace every icon with the Adwaita crosshair
    * "crosshair"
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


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


# Components

Components are things like Mirrors, Images and Overlay Windows.
They all must have a unique name.

Components are enabled by the `use` statement in [Layers](./kdl-layers.md){ data-preview } or the top level.

## Component Depth

Higher depth components appear over the top of components with a lower depth.

Minecraft itself is a "component" with depth `0`. Components with negative depth will appear behind the game, and with positive numbers will appear over the top of the game.

## Images

Images take a path and a destination. 

The destination accepts [Scalar Units](./kdl-intro#scalar-units). They optionally can be [anchored](./kdl-intro#anchored-positions).

Omitting `w` or `h` will default to the actual image dimensions.

```kdl title="~/.config/spyglass/config.kdl"
image "pie-hud" {
    path "/path/to/image.png"

    dst anchor="bottom-left" x=0 y=0
}

image "background" {
    path "/path/to/bg.png"

    dst anchor="center" x=0 y=0 w=(w%)100 h=(h%)200
}
```

### Supported Image Formats

- Non-animated WebP
- PNG ([APNG](https://en.wikipedia.org/wiki/APNG) is not supported)
- JPEG

## Mirrors

Mirrors take a source and destination. Both can be [Anchored](./kdl-intro#anchored-positions) and support [Scalar Units](./kdl-intro#scalar-units).

```kdl
mirror "eye" depth=2 {
    src x=10 y=20 w=30 h=40
    dst anchor="top-right" x=-10 y=5
}
```

## Window Overlays

Window rules define where an overlayed program should be displayed and it's opacity.

The `place` child is [Anchored](./kdl-intro#anchored-positions) and supports [Scalar Units](./kdl-intro#scalar-units).

The `match` child's `tilte` and `app-id` both support Regex.

```kdl
window-rule "ninb" depth=10 {
    match title="^Ninjabrain Bot" app-id="ninjabrainbot-Main"

    place anchor="left" x=-10 y=0
    opacity 0.9
}
```

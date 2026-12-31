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
// Measuring overlay drawn on top of the boat-eye mirror
image "eye-overlay" depth=3 {
    path "/home/user/.config/spyglass/measuring_overlay.png"

    dst anchor="left" x=(w%)2 y=0 w=(w%)42 h=(h%)55
}

// Centred crosshair overlay using its native image dimensions
image "crosshair" depth=5 {
    path "/home/user/.config/spyglass/crosshair.png"

    dst anchor="center" x=0 y=0
}

// Full-screen background image drawn behind Minecraft
image "background" depth=-1 {
    path "/home/user/.config/spyglass/background.png"

    dst anchor="center" x=0 y=0 w=(w%)100 h=(h%)100
}
```

### Supported Image Formats

- Non-animated WebP
- PNG ([APNG](https://en.wikipedia.org/wiki/APNG) is not supported)
- JPEG

## Mirrors

Mirrors take a source and destination. Both can be [Anchored](./kdl-intro#anchored-positions) and support [Scalar Units](./kdl-intro#scalar-units).

Mirrors can be colour-keyed, replacing one colour with another.
You may add a tolerance between `0..=255`, representing how much a colour channel may differ
before it is keyed, the default value being `0`.

You may have up to 32 `#!kdl key` entries and they are tried in order.

Alpha is ignored on the first `#!kdl key` argument but not ignored on the second.
Omitting the second colour implies `#00000000`.

```kdl title="~/.config/spyglass/config.kdl"
// Boat-eye measurement mirror for 384x16384 tall resolution
mirror "eye-measure" depth=2 {
    src x=162 y=7902 w=60 h=580
    dst anchor="left" x=(w%)2 y=0 w=(w%)42 h=(h%)55
}

// Example of a Magnified F3 entity counter
mirror "e-counter" depth=2 {
    src x=1 y=37 w=49 h=9
    dst anchor="top-left" x=(w%)2 y=(h%)2 w=(px)196 h=(px)36
}

// Debug pie chart anchored to the bottom-right of Minecraft's viewport
mirror "pie-chart" depth=2 {
    src anchor="bottom-right" x=0 y=-180 w=320 h=170
    dst anchor="right" x=-20 y=0 w=(px)320 h=(px)170
}

mirror "keyed-mirror" depth=2 {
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

## Window Overlays

Window rules define where an overlaid program should be displayed and it's opacity.

The `place` child is [Anchored](./kdl-intro#anchored-positions) and supports [Scalar Units](./kdl-intro#scalar-units).

The `match` child's `tilte` and `app-id` both support Regex.

```kdl title="~/.config/spyglass/config.kdl"
// Anchor Ninjabrain Bot in the top-right corner with slight transparency
window-rule "ninb" depth=10 {
    match title="^Ninjabrain Bot" app-id="ninjabrainbot-Main"

    place anchor="top-right" x=-10 y=10
    opacity 0.9
}
```

## Text

Overlay text. You can create many spans with bold, a custom colour, and italic.

The `place` child is [Anchored](./kdl-intro#anchored-positions) and supports [Scalar Units](./kdl-intro#scalar-units).

```kdl title="~/.config/spyglass/config.kdl"
text "some-text" depth=1 {
    span "Title: " bold=#true
    span "42%" color="#ff8800"
    span " (italic text)" italic=#true

    place anchor="bottom-right" x=-10 y=-10
}
```

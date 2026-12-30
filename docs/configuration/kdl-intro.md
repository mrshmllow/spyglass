# Introduction

[Spyglass](../) is configured in the KDL language. More info on it's syntax is [here](https://kdl.dev/).

Spyglass configuration is entirely static and declarative.
It was designed while taking much inspiration from the community's published [waywall](https://github.com/tesselslate/waywall)
configurations. The configuration aims to cover the needs of ~90%  with a simpler language.

## Per-section documentation

- [Images, Mirrors, Overlay Windows, and Overlay Text](./kdl-components.md){ data-preview }
- [Layers](./kdl-layers.md){ data-preview }
- [State Layers](./kdl-state-layers.md){ data-preview }
- [Remapping](./kdl-remaps.md){ data-preview }
- [Miscellaneous Top-level Options](./kdl-misc.md)

## Scalar Units

Components support percentage units relative to the window size of Spyglass.
If you play in full screen this is your monitor resolution.

These are denoted with [Type Annotations](https://kdl.dev/#:~:text=%22not%20commented%22-,Type%20Annotations,-KDL%20supports%20type).
Valid types are `#!kdl (px)`, `#!kdl (w%)` and `#!kdl (h%)`. The default is `#!kdl (px)`.
Percentage units (`#!kdl (w%)` and `#!kdl (h%)`) accept floating-point numbers (e.g. `#!kdl (h%)28.5`), while `#!kdl (px)` takes integers.

For example, an image with `#!kdl w=(w%)100 h=(h%)100` will take up 100% of the screen.

Examples of valid unit types:

```kdl title="~/.config/spyglass/config.kdl"
// Full-screen background image drawn behind Minecraft
image "background" depth=-1 {
    path "/home/user/.config/spyglass/background.png"
    dst anchor="center" x=0 y=0 w=(w%)100 h=(h%)100
}

// Narrow vertical viewport (28% of screen height)
layer "thin" group="mode" {
    resolution w=(h%)28 h=(h%)100
}

// Short wide viewport (28% of screen height)
layer "wide" group="mode" {
    resolution w=(w%)100 h=(h%)28
}

// Tall viewport for boat-eye
layer "eye" group="mode" {
    resolution w=(px)384 h=(px)16384
}
```

## Anchored Positions

Some properties take an `anchor`. Possible values for anchors are 
`#!kdl "top-left"`,
`#!kdl "top"`,
`#!kdl "top-right"`,
`#!kdl "left"`,
`#!kdl "right"`,
`#!kdl "bottom-left"`,
`#!kdl "bottom-right"`,
`#!kdl "bottom"`, and
`#!kdl "center"`.

Anchored properties can be offset by their signed `x` and `y` values.


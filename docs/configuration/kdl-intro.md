# Introduction

[Spyglass](../) is configured in the KDL language. More info on it's syntax is [here](https://kdl.dev/).

Spyglass configuration is entirely static and declarative.
It was designed while taking much inspiration from the community's published [waywall](https://github.com/tesselslate/waywall)
configurations. The configuration aims to cover the needs of ~90%  with a simpler language.

## Per-section documentation

- [Images, Mirrors, Overlay Windows](./kdl-components.md){ data-preview }
- [Layers](./kdl-layers.md){ data-preview }
- [State Layers](./kdl-state-layers.md){ data-preview }
- [Remapping](./kdl-remaps.md){ data-preview }
- [Miscellaneous Top-level Options](./kdl-misc.md)

## Scalar Units

Components support percentage units relative to the window size of Spyglass.
If you play in full screen this is your monitor resolution.

These are denoted with [Type Annotations](https://kdl.dev/#:~:text=%22not%20commented%22-,Type%20Annotations,-KDL%20supports%20type).
Valid types are `#!kdl (px)`, `#!kdl (w%)` and `#!kdl (h%)`. The default is `#!kdl (px)`.

For example, an image with `#!kdl w=(w%)100 h=(h%)100` will take up 100% of the screen.

Examples of valid unit types:

```kdl
image "background" depth=-1 {
    path "..."
    // Take up 100% width and 100% height
    dst anchor="center" w=(w%)100 h=(h%)100
}

// a thin layer takes 100% height but only 28% width
layer "thin" group="mode" {
    resolution w=(w%)28 h=(h%)100
}

// eye measure wants absolute pixels!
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

## Scene Properties

These properties can be defined at the top-level or in [Layers](./kdl-layers.md){ data-preview }.

### Use Component

A `use` statement within a layer enables that named component while the layer is active.

A layer can contain any number of `use`es.
For example, this enables a [Mirror](./kdl-components.md#mirrors){ data-preview }
only while while the  thin layer is enabled:

```kdl
mirror "pie-hud" depth=1 { /* .. */ }
layer "thin" group="mode" {
    // ...
    use "pie-hud"
}
```

While this would enable a background image at all times:

```kdl
image "background" depth=-10 { /* .. */ }

use "background"
```

### Theme

A layer can change the [theme](./kdl-intro/#theme) (alongside, of course, [enabling a background image](#use-component)).

```kdl
// default theme
theme {
    background "#03befc"
    cursor-theme "Adwaita"
    cursor-icon "default"
    cursor-size 24
}

layer "thin" {
    theme {
        background "#fcc603"
        cursor-icon "crosshair"
    }
}
```

### Input

A layer can change the sensitivity, repeat values, and keyboard layout.

```kdl
input {
    sensitivity 3.0

    layout "default" options=""
    repeat-rate 40
    repeat-delay 300
}

layer "thin" {
    input {
        layout "default" options="caps:none"
    }
}

layer "eye" group="mode" {
    input {
        sensitivity 1.0
    }
}
```

### Resolution

A layer can change the game's resolution.

```kdl
resolution w=(w%)100 h=(h%)100

layer "thin" group="mode" {
    resolution w=(%h)"28" h=(%h)"100"
}

layer "eye" group="mode" {
    resolution w=(px)384 h=(px)16384
}
```

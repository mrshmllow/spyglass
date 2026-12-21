# Shared Children

These children can be defined at the top-level, in [Layers](./kdl-layers.md){ data-preview }, and [State Layers](./kdl-state-layers.md){ data-preview }.

## Use Component

A `use` statement within a layer enables that named component while the layer is active.

A layer can contain any number of `use`es.
For example, this enables a [Mirror](./kdl-components.md#mirrors){ data-preview }
only while while the  thin layer is enabled:

```kdl title="~/.config/spyglass/config.kdl"
// Show the debug pie-chart mirror only while thin mode is active
mirror "pie-chart" depth=2 {
    src anchor="bottom-right" x=0 y=-180 w=320 h=170
    dst anchor="right" x=-20 y=0 w=(px)320 h=(px)170
}

layer "thin" group="mode" {
    resolution w=(h%)28 h=(h%)100
    use "pie-chart"
}
```

While this would enable a background image at all times:

```kdl title="~/.config/spyglass/config.kdl"
// Draw a full-screen background image behind Minecraft at all times
image "background" depth=-10 {
    path "/home/user/.config/spyglass/background.png"
    dst anchor="center" x=0 y=0 w=(w%)100 h=(h%)100
}

use "background"
```

## Theme

A layer can change the [theme](./kdl-intro/#theme) (alongside, of course, [enabling a background image](#use-component)).

```kdl title="~/.config/spyglass/config.kdl"
// Set a dark compositor background and Xcursor theme by default
theme background="#1e1e2e" cursor-theme="Adwaita" cursor-icon="default" cursor-size=24

// Switch to a crosshair cursor and distinct backdrop while thin mode is active
layer "thin" group="mode" {
    theme background="#181825" cursor-icon="crosshair"
}
```

## Input

A layer can change the sensitivity, repeat values, and keyboard layout.

```kdl title="~/.config/spyglass/config.kdl"
// Base sensitivity, fast key repeat for F3+F render distance, and custom MCSR layout
input {
    sensitivity 1.5

    layout "mc" options="caps:none"
    repeat-rate 40
    repeat-delay 300
}

// Drop sensitivity dramatically for pixel-accurate boat-eye measurement
layer "eye" group="mode" {
    input {
        sensitivity 0.08
    }
}

// Restore the standard US keyboard layout while typing in chat
layer "chat-mode" {
    input {
        layout "us"
    }
}
```

## Resolution

A layer can change the game's resolution.

```kdl title="~/.config/spyglass/config.kdl"
// Fill the full Spyglass window by default
resolution w=(w%)100 h=(h%)100

// Narrow vertical viewport (28% of screen height)
layer "thin" group="mode" {
    resolution w=(h%)28 h=(h%)100
}

// Short wide viewport (28% of screen height)
layer "wide" group="mode" {
    resolution w=(w%)100 h=(h%)28
}

// Tall viewport for boat-eye measurement using exact pixel dimensions
layer "eye" group="mode" {
    resolution w=(px)384 h=(px)16384
}
```

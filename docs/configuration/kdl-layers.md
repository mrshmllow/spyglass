# Layers

Layers enable [Components](./kdl-components.md){ data-preview } and can alter resolution, theme, and input.
They can be enabled by [Actions](./kdl-actions.md){ data-preview } or [Events](./kdl-events.md){ data-preview }.

If layers have a `group`, only 1 layer inside the group will ever be enabled at once.

Read [Shared Children](./kdl-scene-properties.md){ data-preview } for the children that layers accept.

## Example

```kdl title="~/.config/spyglass/config.kdl"
// Boat-eye mirror and measuring overlay for 384x16384 tall mode
mirror "eye-measure" depth=2 {
    src x=162 y=7902 w=60 h=580
    dst anchor="left" x=(w%)2 y=0 w=(w%)42 h=(h%)55
}

image "eye-overlay" depth=3 {
    path "/home/user/.config/spyglass/measuring_overlay.png"
    dst anchor="left" x=(w%)2 y=0 w=(w%)42 h=(h%)55
}

// E-counter and pie-chart mirrors for thin mode
mirror "e-counter" depth=2 {
    src x=1 y=37 w=49 h=9
    dst anchor="top-left" x=(w%)2 y=(h%)2 w=(px)196 h=(px)36
}

mirror "pie-chart" depth=2 {
    src anchor="bottom-right" x=0 y=-180 w=320 h=170
    dst anchor="right" x=-20 y=0 w=(px)320 h=(px)170
}

// Full-screen background image drawn behind Minecraft
image "background" depth=-1 {
    path "/home/user/.config/spyglass/background.png"
    dst anchor="center" x=0 y=0 w=(w%)100 h=(h%)100
}

// Anchor Ninjabrain Bot in the top-right corner
window-rule "ninb" depth=10 {
    match title="^Ninjabrain Bot" app-id="ninjabrainbot-Main"
    place anchor="top-right" x=-10 y=10
    opacity 0.9
}

// Mutually exclusive resolution modes (enabling one disables the others in group="mode")
layer "thin" group="mode" {
    resolution w=(h%)28 h=(h%)100

    use "e-counter"
    use "pie-chart"
    use "background"
}

layer "wide" group="mode" {
    resolution w=(w%)100 h=(h%)28

    use "background"
}

layer "eye" group="mode" {
    resolution w=(px)384 h=(px)16384
    input { sensitivity 0.08 }

    use "eye-measure"
    use "eye-overlay"
    use "e-counter"
    use "background"
}

// Orthogonal layers that exist outside of a group.
layer "chat-mode" {
    input { layout "us" }
    clear-remaps
}

layer "ninb" { use "ninb" }

// Toggle resolution modes while in game (ignoring F3 chords)
action "*-r" while="cursor-grabbed" unless-held="F3" { toggle-layer "thin" }
action "*-g" while="cursor-grabbed" unless-held="F3" { toggle-layer "eye" }
action "*-v" while="cursor-grabbed" unless-held="F3" { toggle-layer "wide" }

// Toggle Ninjabrain Bot and chat mode manually
action "Ctrl-N" { toggle-layer "ninb" }
action "Insert" { toggle-layer "chat-mode" }

// Show Ninjabrain Bot for 10 seconds whenever F3+C is pressed to copy coordinates
action "*-c" when-held="F3" passthrough=#true {
    enable-layer "ninb" duration=10
}
```

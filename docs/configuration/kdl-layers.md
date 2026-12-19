# Layers

Layers enable [Components](./kdl-components.md){ data-preview } and can alter resolution, theme, and input.
They can be enabled by [Actions](./kdl-actions.md){ data-preview } or [Events](./kdl-events.md){ data-preview }.

If layers have a `group`, only 1 layer inside the group can be enabled at once.

```kdl title="~/.config/spyglass/config.kdl"
mirror "eye" { /* ... */ }
mirror "pie-hud" depth=1 { /* ... */ }
image "background" depth=-1 { /* ... */ }
window-rule "ninb" depth=2 { /* ... */ }

layer "thin" group="mode" {
    resolution w=(%h)"28" h=(%h)"100"

    use "pie-hud"
    use "background"
}

layer "wide" group="mode" {
    resolution w=(%w)"100" h=(%h)"28"

    use "background"
}

layer "eye" group="mode" {
    resolution w=(px)384 h=(px)16384
    input { sensitivity 0.08 }

    use "background"
}

layer "menu-typing" while="menu" {
    input { layout "us" }
    clear-remaps
}

layer "ninb" { use "ninb" }

action "*-r" while="in-game" unless-held="F3" { toggle-layer "thin" }
action "*-g" while="in-game" unless-held="F3" { toggle-layer "eye" }
action "*-v" while="in-game" unless-held="F3" { toggle-layer "wide" }
action "Ctrl-N" { toggle-layer "ninb" }

// you can also enable layers for a duration!
action "*-c" when-held="F3" passthrough=#true {
    enable-layer "ninb" duration=10
}
```

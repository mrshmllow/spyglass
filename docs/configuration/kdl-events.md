# Events

`#!kdl on` blocks perform [Actions](./kdl-actions){ data-preview } triggered by events.

Valid events are `#!kdl "startup"`, `#!kdl "world-join"`, `#!kdl "world-leave"`, `#!kdl "enter"`, `#!kdl "leave"`.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use all events, except `#!kdl "startup"`. The older state output mod is not supported.

The `#!kdl "enter"` and `#!kdl "leave"` events take a second state argument. They are triggered when these states first become applicable and when they stop becoming applicable.
Possible states are `#!kdl "in-game"`, `#!kdl "in-gui"`, `#!kdl "paused"`, `#!kdl "no-world"`.

```kdl title="~/.config/spyglass/config.kdl"
// Lifecycle events
on "startup" { /* ... */ }
on "world-join" { /* ... */ }
on "world-leave" { /* ... */ }

// Fires once when a game state becomes active
on "enter" "in-game" { /* ... */ }
on "enter" "in-gui" { /* ... */ }
on "enter" "paused" { /* ... */ }
on "enter" "no-world" { /* ... */ }

// Fires once when a game state stops being active
on "leave" "in-game" { /* ... */ }
on "leave" "in-gui" { /* ... */ }
on "leave" "paused" { /* ... */ }
on "leave" "no-world" { /* ... */ }
```

## Examples

```kdl title="~/.config/spyglass/config.kdl"
// Reset resolution modes and overlays when quitting to title/wall
on "world-leave" {
    disable-layer "thin"
    disable-layer "wide"
    disable-layer "eye"
    disable-layer "ninb"
    disable-layer "chat-mode"
}

// Un-squish the pause menu
on "enter" "paused" {
    disable-layer "thin"
    disable-layer "wide"
    disable-layer "eye"
}

// Restore Keymaps on gameplay
on "enter" "in-game" {
    disable-layer "chat-mode"
}

// Startup with Ninjabrain Bot enabled
on "startup" {
    enable-layer "ninb"
}
```

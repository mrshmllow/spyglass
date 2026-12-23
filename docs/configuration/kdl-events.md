# Events

`#!kdl on` blocks perform [Actions](./kdl-actions){ data-preview } triggered by events.

Valid events are `#!kdl "startup"`, `#!kdl "enter"`, `#!kdl "leave"`.

The `#!kdl "enter"` and `#!kdl "leave"` events take a second state argument. They are triggered when these states first become applicable and when they stop becoming applicable.
Possible states are `#!kdl "cursor-grabbed"`, `#!kdl "cursor-free"`, `#!kdl "no-world"`, `#!kdl "world"`.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use `#!kdl "no-world"` and `#!kdl "world"`. The older state output mod is not supported.


```kdl title="~/.config/spyglass/config.kdl"
// Lifecycle events
on "startup" { /* ... */ }

// Fires once when a game state becomes active
on "enter" "cursor-grabbed" { /* ... */ }
on "enter" "cursor-free" { /* ... */ }
on "enter" "no-world" { /* ... */ }
on "enter" "world" { /* ... */ }

// Fires once when a game state stops being active
on "leave" "cursor-grabbed" { /* ... */ }
on "leave" "cursor-free" { /* ... */ }
on "leave" "no-world" { /* ... */ }
on "leave" "world" { /* ... */ }
```

## Examples

```kdl title="~/.config/spyglass/config.kdl"
// Reset resolution modes and overlays when quitting to title/wall
on "leave" "world" {
    disable-layer "thin"
    disable-layer "wide"
    disable-layer "eye"
    disable-layer "ninb"
    disable-layer "chat-mode"
}

// Restore Keymaps on gameplay
on "enter" "world" {
    disable-layer "chat-mode"
}

// Startup with Ninjabrain Bot enabled
on "startup" {
    enable-layer "ninb"
}
```

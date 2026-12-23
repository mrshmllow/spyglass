# Actions

These action children can be used by both [`action` blocks](./kdl-keybindings.md){ data-preview } and [`on` blocks](./kdl-events.md){ data-preview }.

## Spawn Process

Spawns a process. If `key` is provided, only one process will be spawned until the previous process with the same key quits.

```kdl
// only one process with the "ninb" key will ever be spawned (until the previous dies)
on "startup" {
    spawn key="ninb" "java" "-jar" "/path/to/ninb.jar"
}

// spawns every time Ctrl-P is pressed.
action "Ctrl-P" {
    spawn "some-program" "with" "args"
}
```

## Toggle Layer

The `#!kdl toggle-layer` child toggles the layer with the given name.

```kdl title="~/.config/spyglass/config.kdl"
action "Ctrl-N" { toggle-layer "ninb" }

// Toggle thin mode while in game without interfering with F3 chords
action "*-r" while="cursor-grabbed" unless-held="F3" { toggle-layer "thin" }

// Toggle chat mode to pause remaps and restore layout
action "Insert" { toggle-layer "chat-mode" }
```

## Enable Layer

The `#!kdl enable-layer` child enables the layer with the given name (and disables any grouped peers).

It also takes an optional `duration` in seconds, after which the layer is disabled automatically.

```kdl title="~/.config/spyglass/config.kdl"
// Enter chat mode automatically when pressing T, passing T through to open Minecraft chat
action "*-t" while="cursor-grabbed" unless-held="F3" passthrough=#true {
    enable-layer "chat-mode"
}

// Show Ninjabrain Bot for 10 seconds whenever F3+C is pressed to copy coordinates
action "*-c" when-held="F3" passthrough=#true {
    enable-layer "ninb" duration=10
}
```

## Disable Layer

The `#!kdl disable-layer` child disables the layer with the given name.

```kdl title="~/.config/spyglass/config.kdl"
// Exit chat mode and hide Ninjabrain Bot on Escape while still passing Escape to Minecraft
action "Escape" passthrough=#true {
    disable-layer "chat-mode"
    disable-layer "ninb"
}

// Exit chat mode when submitting a message with Enter
action "Return" passthrough=#true {
    disable-layer "chat-mode"
}
```

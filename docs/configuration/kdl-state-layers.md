# State Layers

State Layers take the same [scene children](./kdl-scene-properties.md){ data-preview } as layers, but they are enabled according to the state of the game.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use this feature (the older state output mod is not supported).

Possible states are `#!kdl "in-game"`, `#!kdl "in-gui"`, `#!kdl "paused"`, `#!kdl "no-world"`.
State Layers do not have a name or group, and can't be enabled from an action.

Read [Shared Children](./kdl-scene-properties.md){ data-preview } for the children that State Layers accept.

## Example

```kdl title="~/.config/spyglass/config.kdl"
image "crosshair" depth=5 {
    path "/home/user/.config/spyglass/crosshair.png"
    dst anchor="center" x=0 y=0
}

// Enable the crosshair cursor and overlay only while actively playing
while "in-game" {
    theme cursor-icon="crosshair"
    use "crosshair"
}

// Un-squish the window and pause remaps while the pause menu is open
while "paused" {
    resolution w=(w%)100 h=(h%)100
    clear-remaps
}

// Disable remaps and restore a US layout on title screens
while "no-world" {
    input { layout "us" }
    clear-remaps
}
```

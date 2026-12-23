# State Layers

State Layers take the same [scene children](./kdl-scene-properties.md){ data-preview } as layers, but they are enabled according to the state of the game.

Possible states are `#!kdl "cursor-grabbed"`, `#!kdl "cursor-free"`, `#!kdl "no-world"`, `#!kdl "world"`.

State Layers do not have a name or group, and can't be enabled from an action.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use `#!kdl "no-world"` and `#!kdl "world"` (the older state output mod is not supported).

Read [Shared Children](./kdl-scene-properties.md){ data-preview } for the children that State Layers accept.

## Example

```kdl title="~/.config/spyglass/config.kdl"
// Enable the crosshair cursor while in a world
while "world" {
    theme cursor-icon="crosshair"
}

// Disable remaps and restore a US layout on title screens
while "no-world" {
    input { layout "us" }
    clear-remaps
}
```

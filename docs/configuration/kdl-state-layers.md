# State Layers

State Layers take the same children as [Layers](./kdl-layers.md#layer-properties){ data-preview } but they are enabled according to the state of the game.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use this feature (the older state output mod is not supported).

Possible states are `#!kdl "in-game"` and `#!kdl "in-menu"`. State Layers do not have a name or group, and can't be enabled from an action.

```kdl
while "in-game" {
    theme { cursor-icon "crosshair" }

    use "some-component"

    // ...all possible layer values
}
```

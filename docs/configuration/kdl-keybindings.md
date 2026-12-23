# Keybindings

Actions let you bind some key to an action. They can activate [Layers](./kdl-layers){ data-preview }.

```kdl title="~/.config/spyglass/config.kdl"
// Toggle thin, eye-measure, and wide modes while in game (ignoring F3 chords)
action "*-r" while="cursor-grabbed" unless-held="F3" { toggle-layer "thin" }
action "*-g" while="cursor-grabbed" unless-held="F3" { toggle-layer "eye" }
action "*-v" while="cursor-grabbed" unless-held="F3" { toggle-layer "wide" }

// Manually toggle the Ninjabrain Bot overlay and chat-mode remap pause
action "Ctrl-N" { toggle-layer "ninb" }
action "Insert" { toggle-layer "chat-mode" }
```

Specifying modifiers declares that *exactly* those modifiers are required to be held for the action to apply.
The `*-` wild-card modifier means pressing the key will always trigger the action.

## State Gating

The `while` property makes an action only apply while that state is active.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use `#!kdl "no-world"` and `#!kdl "world"` (the older state output mod is not supported).

Possible states are `#!kdl "cursor-grabbed"`, `#!kdl "cursor-free"`, `#!kdl "no-world"`, `#!kdl "world"`.

## Key Hold Gating

The `unless-held` and `when-held` properties make an action only apply while that key is being held or not held on the keyboard.

All possible values for `unless-held` and `when-held` are listed in https://xkbcommon.org/doc/current/xkbcommon-keysyms_8h.html, with the `XKB_KEY_` prefix *removed* and matched case-insensitive.

## Pass-through

If the `passthrough` boolean is `#true`, then the action will still be delivered to Minecraft instead of being consumed.

The default value is `#false`.

```kdl title="~/.config/spyglass/config.kdl"
// Show Ninjabrain Bot for 10 seconds on F3+C while still letting Minecraft copy coordinates
action "*-c" when-held="F3" passthrough=#true {
    enable-layer "ninb" duration=10
}

// Open Minecraft chat normally with T while activating chat mode to pause remaps
action "*-t" while="cursor-grabbed" unless-held="F3" passthrough=#true {
    enable-layer "chat-mode"
}
```

## Syntax

The action strings expect zero or more `-` separated [modifier keys](#modifier-aliases), with the last segment referring to a xkbcommon key or a [button](#mouse-button-aliases).

Everything is case-insensitive.

All possible values for the keys are listed in https://xkbcommon.org/doc/current/xkbcommon-keysyms_8h.html, with the `XKB_KEY_` prefix *removed* and matched case-insensitive.

!!! note
    The character `-` is syntax. To express ++ctrl+minus++ (meaning the minus key itself), you must write `Ctrl-minus`.

### Modifier Aliases

| Kind | Aliases |
|---|---|
| ++ctrl++ | `ctrl`, `control` |
| ++altgr++ | `altgr`, `mod5`, `level3` |
| ++left-alt++ | `alt` |
| ++shift++ | `shift` |
| ++super++ / ++win++ | `super`, `logo`, `mod4` |
| ++left-button++ | `lmb`, `m1`, `mouse1`, `leftmouse` |
| ++middle-button++ | `mmb`, `m3`, `mouse3`, `middlemouse` |
| ++right-button++ | `rmb`, `m2`, `mouse2`, `rightmouse` |
| ++x-button1++ | `mb4`, `m4`, `mouse4` |
| ++x-button2++ | `mb5`, `m5`, `mouse5` |

### Mouse Button Aliases

| Kind | Aliases |
|---|---|
| ++left-button++ | `lmb`, `m1`, `mouse1`, `leftmouse` |
| ++middle-button++ | `mmb`, `m3`, `mouse3`, `middlemouse` |
| ++right-button++ | `rmb`, `m2`, `mouse2`, `rightmouse` |
| ++x-button1++ | `mb4`, `m4`, `mouse4` |
| ++x-button2++ | `mb5`, `m5`, `mouse5` |

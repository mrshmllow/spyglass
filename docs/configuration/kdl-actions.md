# Actions

Actions let you bind some key to an action. They can activate [Layers](./kdl-layers){ data-preview }.

```kdl
action "*-r" while="in-game" unless-held="F3" { toggle-layer "thin" }
action "*-g" while="in-game" unless-held="F3" { toggle-layer "eye" }
action "*-v" while="in-game" unless-held="F3" { toggle-layer "wide" }
action "Ctrl-N" { toggle-layer "ninb" }
```

Specifying modifiers declares that *exactly* those modifiers are required to be held for the action to apply.
The `*-` wild-card modifier means pressing the key will always trigger the action.

## State Gating

The `while` property makes an action only apply while that state is active.

You must have the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance to use this feature (the older state output mod is not supported).

Possible states are `#!kdl "in-game"` and `#!kdl "in-menu"`.

## Key Hold Gating

The `unless-held` and `when-held` properties make an action only apply while that key is being held or not held on the keyboard.

All possible values for `unless-held` and `when-held` are listed in https://xkbcommon.org/doc/current/xkbcommon-keysyms_8h.html, with the `XKB_KEY_` prefix *removed* and matched case-insensitive.

## Pass-through

If the `passthrough` boolean is `#true`, then the action will still be delivered to Minecraft instead of being consumed.

The default value is `#false`.

```kdl
action "*-c" when-held="F3" passthrough=#true { /* ... */ }
```

## Statements

### Toggle Layer

The `#!kdl toggle-layer` child toggles the layer with the given name.

```kdl
action "Ctrl-N" { toggle-layer "ninb" }
```

### Enable Layer

The `#!kdl enable-layer` child enables the layer with the given name (and disables any grouped peers).

It also takes an optional `duration` in seconds, after which the layer is disabled automatically.

```kdl
action "*-1" { enable-layer "thin" }

action "*-c" when-held="F3" passthrough=#true {
    enable-layer "ninb" duration=10
}
```

### Disable Layer

The `#!kdl disable-layer` child disables the layer with the given name.

```kdl
action "Escape" passthrough=#true { disable-layer "ninb" }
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

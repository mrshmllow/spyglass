# Remapping

Remaps can be declared at the top level of the configuration, and they can be completely disabled by a layer.

```kdl title="~/.config/spyglass/config.kdl"
// Remap side mouse button 5 to F3
remap "MB5" "F3"
// Remap side mouse button 4 to Backspace
remap "MB4" "BackSpace"
// Remap Caps Lock to Right Shift
remap "Caps_Lock" "Shift_R"

// Disable all remaps while typing in chat or menus
layer "chat-mode" {
    clear-remaps
}
```

Specifying modifiers indicates that they are required for the remap to apply. Without any modifiers, a remap will always trigger. With modifiers, they will only trigger with at least those modifiers held.

## Examples

Remap all usage of ++t++ to ++shift+f3++:

```kdl title="~/.config/spyglass/config.kdl"
// Open the debug pie chart (Shift+F3) with a single key
remap "t" "Shift-F3"
```

Remap all usage of ++shift+alt+ctrl+t++ to ++g++:

```kdl title="~/.config/spyglass/config.kdl"
// Trigger G only when Shift, Alt, and Ctrl are all held with T
remap "Shift-Alt-Ctrl-t" "g"
```

An example of hotbar remaps are quite easy, too:

```kdl title="~/.config/spyglass/config.kdl"
// Move hard-to-reach hotbar slots 6-9 onto Z, X, C, and V
remap "z" "6"
remap "x" "7"
remap "c" "8"
remap "v" "9"
```

## Syntax

The remap strings expect zero or more `-` separated [modifier keys](#modifier-aliases), with the last segment referring to a xkbcommon key or a [button](#mouse-button-aliases).

Everything is case-insensitive.

All possible values for the keys are listed in https://xkbcommon.org/doc/current/xkbcommon-keysyms_8h.html, with the `XKB_KEY_` prefix *removed* and matched case-insensitive.

!!! note
    In `RemapSpec` the character `-` is syntax. To express ++ctrl+minus++ (meaning the minus key itself), you must write `Ctrl-minus`.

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

# Remapping

Remaps can be declared at the top level of the configuration.

```kdl title="~/.config/spyglass/config.kdl"
// Remap side mouse button 4 to Backspace
remap "MB4" "BackSpace"
// Remap Caps Lock to Right Shift
remap "Caps_Lock" "Shift_R"
```

Remaps are stored as one-to-one, and any duplicate (source or destination) will be overridden or removed.

!!! note "Rule A.10.1 Compliance"

    Remap destinations are blocked to comply with rule `A.10.1`.

    For example, if you have `#!kdl remap "x" "y"`, pressing "y" on your keyboard will be disabled, because the game input "y" can only have one key (which x has been remapped to).


## Examples

An example of hotbar remaps are quite easy:

```kdl title="~/.config/spyglass/config.kdl"
// Move hard-to-reach hotbar slots 6-9 onto Z, X, C, and V
remap "z" "6"
remap "x" "7"
remap "c" "8"
remap "v" "9"
```

## Syntax

The remap strings expect a single xkbcommon key or a [button](#mouse-button-aliases).

Everything is case-insensitive.

All possible values for the keys are listed in https://xkbcommon.org/doc/current/xkbcommon-keysyms_8h.html, with the `XKB_KEY_` prefix *removed* and matched case-insensitive.

### Mouse Button Aliases

| Kind | Aliases |
|---|---|
| ++left-button++ | `lmb`, `m1`, `mouse1`, `leftmouse` |
| ++middle-button++ | `mmb`, `m3`, `mouse3`, `middlemouse` |
| ++right-button++ | `rmb`, `m2`, `mouse2`, `rightmouse` |
| ++x-button1++ | `mb4`, `m4`, `mouse4` |
| ++x-button2++ | `mb5`, `m5`, `mouse5` |

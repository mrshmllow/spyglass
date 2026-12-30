# Usage

## Overlay Windows

Overlay windows that do not have their position locked by a window rule can be dragged by holding ++alt+left-button++.

## Opening Visual Editor

Press ++ctrl+i++ to open the visual editor.

## Display Server Selection

Spyglass will launch Minecraft based on `XDG_SESSION_TYPE`.
You can change this in your Launcher environment overrides.

Any functional differences between `x11` and `wayland` are documented here.

### Running Minecraft in XWayland

If `XDG_SESSION_TYPE=x11`, Spyglass will launch Minecraft *exclusively* through it's xwayland-satellite instance.

!!! note

    While `XDG_SESSION_TYPE=x11`, Spyglass will only use a single static cursor shape.
    More explanation is given in the [Cursor](./configuration/kdl-misc.md#cursor){ data-preview } docs.

### Running Minecraft in Wayland

If `XDG_SESSION_TYPE=wayland`, Spyglass will launch Minecraft *exclusively* through it's Wayland server. It is unclear from my testing if any specific GLFW patch is necessary in this mode.

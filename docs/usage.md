# Usage

## Opening Visual Editor

Press ++ctrl+i++ to open the visual editor.

## Running Minecraft in XWayland

If `XDG_SESSION_TYPE=x11`, Spyglass will launch Minecraft *exclusively* through it's xwayland-satellite instance. This usually does not cause any problems.

## Running Minecraft in Wayland

If `XDG_SESSION_TYPE=wayland`, Spyglass will launch Minecraft *exclusively* through it's Wayland server. It is unclear from my testing if any specific GLFW patch is necessary in this mode.

# Spyglass

<p align="center">
    <picture><img alt="wont support xserver" height="40" src="./docs/assets/xserver_vector.svg"></picture>
    <a href="https://github.com/sponsors/mrshmllow"><img alt="ghsponsors-singular" height="40" src="https://cdn.jsdelivr.net/npm/@intergrav/devins-badges@3/assets/compact/donate/ghsponsors-singular_vector.svg"></a>
</p>

## Introduction

little experimental minecraft compositor for speedrunning configured with KDL

- [x] Remaps
- [x] Actions
- [x] Mirrors
    - [ ] Shaders
    - [ ] Colour Keying
- [x] Resizing
- [x] Image Overays
- [x] Direct Scanout
    - [ ] Forward raw Dmabuf when there are no scene objects.
- [x] Custom Cursors
- [x] Tearing
- [x] Animated images
- [x] Actions
- [x] Sensitivity
- [ ] ~~Lua API~~ (not planned, anymore.)
- [x] Ninjabrainbot
    - [x] XWayland support
    - [x] Multiple top-level guests
    - [x] Clipboard Sharing
    - [x] Window Rules (Anchoring, opacity)
    - [ ] Pop-out Ninjabrainbot
- [x] Documentation

Right now, the KDL config (`~/.config/spyglass/config.kdl`) looks something like this:

```kdl
theme background="#6b1465" cursor-icon="default"

remap "z" "6"
remap "x" "7"
remap "c" "8"
remap "v" "9"

mirror "eye-measure" depth=2 {
    src x=162 y=7902 w=60 h=580
    dst anchor="top-left" x=0 y=414 w=1088 h=612
}

// supports gifs too! (and animated webp / apng)
image "gif-overlay" depth=1 {
    path "/config/overlay.gif"
    dst anchor="top-left" x=20 y=20 w=224 h=128
}

image "eye-overlay" depth=3 {
    path "/config/overlay.png"
    dst anchor="top-left" x=0 y=414 w=1088 h=612
}

use "gif-overlay"

layer "thin" group="mode" {
    resolution w=350 h=1100
}

layer "eye" group="mode" {
    resolution w=384 h=16384
    use "eye-measure"
    use "eye-overlay"
}

action "g" { toggle-layer "eye" }
action "r" { toggle-layer "thin" }
```

## License

The source code is licensed under GNU General Public License GPL-3.0-only (see [COPYING](COPYING)).

Adwaita Sans and Adwaita Mono, in `assets/fonts/`, are licensed separately under OFL-1.1 (see [LICENSE](assets/fonts/adwaita/LICENSE)).

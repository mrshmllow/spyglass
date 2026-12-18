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
- [ ] WebP / GIF animated images
- [x] Actions
- [x] Sensitivity
- [ ] ~~Lua API~~
- [x] Ninjabrainbot
    - [x] XWayland support
    - [x] Multiple top-level guests
    - [x] Clipboard Sharing
    - [x] Window Rules (Anchoring, opacity)
    - [ ] Pop-out Ninjabrainbot
- [ ] Documentation

Right now, the KDL config looks something like this:

```kdl
default-profile "hi"

profile "hi" default-scene="default" {
	scene "default" {
		theme background="#6b1465" {
			ninb-anchor "top"
			cursor-shape "default"
		}

		remap "z" "6"
		remap "x" "7"
		remap "c" "8"
		remap "v" "9"

		action "g" toggle-scene="eye"
		action "r" toggle-scene="thin"

        // supports gifs too! (and webp)
		image "/config/overlay.gif" {
			dst x=20 y=20 w=224 h=128
		}
	}

	scene "thin" {
		extend "default"
		resolution 350 1100
	}

	scene "eye" {
		extend "default"
		resolution 384 16384

		mirror {
			src x=162 y=7902 w=60 h=580
			dst x=0 y=414 w=1088 h=612
		}

		image "/config/overlay.png" {
			dst x=0 y=414 w=1088 h=612
		}
	}
}
```

## License

The source code is licensed under GNU General Public License GPL-3.0-only (see [COPYING](COPYING)).

Adwaita Sans and Adwaita Mono, in `assets/fonts/`, are licensed separately under OFL-1.1 (see [LICENSE](assets/fonts/adwaita/LICENSE)).

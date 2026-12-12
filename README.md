<p align="center">
    <a href="https://github.com/mrshmllow/spyglass"><img alt="github" height="56" src="https://cdn.jsdelivr.net/npm/@intergrav/devins-badges@3/assets/cozy/available/github_vector.svg"></a>
    <picture><img alt="rust" height="56" src="./docs/assets/rust_vector.svg"></picture>
    <picture><img alt="webassembly" height="56" src="https://cdn.jsdelivr.net/npm/@intergrav/devins-badges@3/assets/cozy/built-with/webassembly_vector.svg"></picture>
    <picture><img alt="wont support xserver" height="56" src="./docs/assets/xserver_vector.svg"></picture>
    <a href="https://github.com/sponsors/mrshmllow"><img alt="ghsponsors-singular" height="56" src="https://cdn.jsdelivr.net/npm/@intergrav/devins-badges@3/assets/cozy/donate/ghsponsors-singular_vector.svg"></a>
</p>

little experimental minecraft compositor for speedrunning. currently, the plan is that you will be able to write the configuration in any language via wasm components, but we will vendor 2 builin config backends (KDL and Lua)

- [x] Remaps
- [x] Actions
- [x] Mirrors
    - [ ] Colour Keying
- [x] Resizing
- [x] Image Overays
- [x] Direct Scanout
- [x] Custom Cursors
- [x] Tearing
- [ ] WebP / GIF animated images
- [x] Actions
- [x] Sensitivity
- [ ] Lua API
- [ ] XWayland support
- [ ] Ninjabrainbot (Multiple top level guests)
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
	}
}
```

<img width="128" height="128" alt="Invicon_Spyglass-32x" src="https://github.com/user-attachments/assets/547f1f15-4987-4b13-940e-06dcfc3dad31" />


little experimental minecraft compositor for speedrunning. currently, the plan is that you will be able to write the configuration in any language via wasm components, but we will vendor 2 builin config backends (KDL and Lua)

- [x] Remaps
- [x] Mirrors
- [x] Resizing
- [x] Images
- [ ] WebP / GIF animated images
- [x] Actions
- [ ] Ninjabrainbot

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

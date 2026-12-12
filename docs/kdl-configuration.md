# KDL Configuration

## XWayland-Satellite

Spyglass requires [xwayland-satellite](https://github.com/Supreeeme/xwayland-satellite). Read [installation](./installation). 

If it's not in your `$PATH` you may pass a custom location:

```kdl title="~/.config/spyglass/config.kdl"
xwayland-satellite "/nix/store/...-xwayland-satellite-0.8.3/bin/xwayland-satellite"

// top level ...
```

## Tearing

Enable tearing hint [(requires host support)](https://wayland.app/protocols/tearing-control-v1#compositor-support).

```kdl title="~/.config/spyglass/config.kdl"
tearing

// top level ...
```

## Profiles

You may define multiple scenes at the top level. Scenes are local to their defined profile.

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    // ranked scenes...
}

profile "seedqueue" default-scene="default" {
    // seedqueue scenes...
}
```

## Scenes

You may define any number of scenes within a profile. Scenes define input, remaps, bound actions, cursor shape, images, mirrors, etc.

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    scene "default" {
        theme background="#6b1465" {
            ninb-anchor "top"
            cursor-shape "default"
        }

        remap "Tab" "F3"

        action "g" toggle-scene="eye"
        action "r" toggle-scene="thin"
    }

    // more ... eye, thin
}
```

### Scene Extension

Scenes can extend another scene, for example, you may have your default scene setup basic remaps while scenes that extend it add overlays and images.

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    scene "default" {
        theme background="#6b1465" {
            ninb-anchor "top"
            cursor-shape "default"
        }

        remap "Tab" "F3"

        action "g" toggle-scene="eye"
        action "r" toggle-scene="thin"
    }

    scene "thin" {
        extend "default"
        resolution 350 1100

        image "/config/some-image.png" {
            dst x=50 y=50 w=224 h=128
        }
    }

    scene "eye" {
        extend "default"
        resolution 384 16384

        mirror {
            src x=162 y=7902 w=60 h=580
            dst x=0 y=414 w=1088 h=612
        }
    }

    scene "thin-eye" {
        extend "eye"
        extend "thin"
    }
}
```

<div class="result" markdown>

As an illustration, `thin` and `eye` rely on `default`, while `thin-eye` extends both of them.

``` mermaid
graph LR
  A((Default)) --->|Options| B((Thin));
  A --->|Options| C((Eye));
  C --->|Options| D((Thin Eye));
  B --->|Options| D;
```

</div>

!!! warning "Circler Dependencies"
    
    Ensure your scene extensions don't create circular dependencies! A dependency graph like this will be rejected:

    ``` mermaid
    graph LR
      A((Default)) -->|Options| B((Thin));
      B -->|Options| D((Eye));
      D -->|Options| B;
    ```

### Resolution

Accepts a width and height.

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    scene "default" {
        resolution 350 1100

        // ..
    }
}
```

### Input

#### Sensitivity

Defaults to `1.0`. Multiplies both normal and raw relative pointer motion.

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    scene "default" {
        input {
            sensitivity 5.0
        }
    }
}
```

### Remaps

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    scene "default" {

    }
}
```

### Actions

When pressed the `toggle-scene` switches back and forth between the passed scene and the scene it was defined in. This works particularly well if the scene extends it, so you don't need to write a second action to swap back again.

```kdl title="~/.config/spyglass/config.kdl"
default-profile "ranked"

profile "ranked" default-scene="default" {
    scene "default" {
        action "g" toggle-scene="eye"

        // ...
    }

    scene "eye" {
        extend "default"
        // ...
    }
}
```

### Images

### Mirrors

## Plugin Debug Mode

Enable debug window. This window displays the inner-state of the plugin itself, not spyglass.

```kdl title="~/.config/spyglass/config.kdl"
debug

// top level ...
```

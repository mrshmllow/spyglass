# Installation

## From a package manager

=== ":simple-flatpak: Flatpak"

    Download the latest `.flatpak` file from https://github.com/mrshmllow/spyglass/releases.

    Development builds can be found here https://github.com/mrshmllow/spyglass/actions/workflows/build.yml?query=branch%3Atrunk+is%3Acompleted
    and by downloading the `spyglass-x86_64.flatpak` artifact.

    Double click or otherwise `flatpak install` this `.flatpak` file.

    Use `/app/extensions/bin/spyglass wrap --` as your wrapper program.

=== ":simple-nixos: Nix"

    You can build spyglass with this command:

    ```sh
    nix build github:mrshmllow/spyglass#spyglass --print-out-paths
    ```

    Use `spyglass wrap --` as your wrapper program.

=== ":simple-debian: Debian / Ubuntu"

    Download the latest `.deb` file from https://github.com/mrshmllow/spyglass/releases.

    Development builds can be found here https://github.com/mrshmllow/spyglass/actions/workflows/build.yml?query=branch%3Atrunk+is%3Acompleted
    and by downloading the `spyglass-deb` artifact.

    Install it with:

    ```sh
    sudo apt install ./spyglass_*.deb
    ```

    Use `spyglass wrap --` as your wrapper program.

=== ":simple-fedora: Fedora"

    Download the latest `.rpm` file from https://github.com/mrshmllow/spyglass/releases.

    Development builds can be found here https://github.com/mrshmllow/spyglass/actions/workflows/build.yml?query=branch%3Atrunk+is%3Acompleted
    and by downloading the `spyglass-rpm` artifact.

    Install it with:

    ```sh
    sudo dnf install ./spyglass-*.rpm
    ```

    Use `spyglass wrap --` as your wrapper program.

=== ":simple-archlinux: Arch Linux"

    Download the latest `.pkg.tar.zst` file from https://github.com/mrshmllow/spyglass/releases.

    Development builds can be found here https://github.com/mrshmllow/spyglass/actions/workflows/build.yml?query=branch%3Atrunk+is%3Acompleted
    and by downloading the `spyglass-archlinux` artifact.

    Install it with:

    ```sh
    sudo pacman -U ./spyglass-*.pkg.tar.zst
    ```

    Use `spyglass wrap --` as your wrapper program.

## In your instance

Spyglass is most useful with the [Hermes](https://github.com/DuncanRuns/Hermes) mod installed on the instance (the older state output mod is not supported). You need it to use the `#!kdl "world"` and `#!kdl "no-world"` states in
[`#!kdl on` blocks](./configuration/kdl-events){ data-preview },
[keymap state-gating](./configuration/kdl-keybindings#state-gating){ data-preview },
and [state layers](./configuration/kdl-state-layers){ data-preview }.

set script-interpreter := ["/usr/bin/env", "nix", "shell", "nixpkgs#bash", "nixpkgs#uv", "nixpkgs#python3", "nixpkgs#git", "--command", "bash"]
alias kdl := cargo-kdl
alias docs := docs-serve

default: flatpak-build-x86

[group('flatpak')]
[working-directory('package')]
flatpak-build-x86: flatpak-add-remote flatpak-refresh-cargo
    # rofile fuse was causing problems for me personally
    flatpak-builder \
        --force-clean \
        --user \
        --install-deps-from=flathub \
        --repo=repo \
        --install builddir \
        --disable-rofiles-fuse \
        --arch=x86_64 \
        org.prismlauncher.PrismLauncher.Extension.spyglass.yml

[group('flatpak')]
[working-directory('package')]
flatpak-build-aarch: flatpak-add-remote flatpak-refresh-cargo
    # rofile fuse was causing problems for me personally
    flatpak-builder \
        --force-clean \
        --user \
        --install-deps-from=flathub \
        --repo=repo \
        --install builddir \
        --disable-rofiles-fuse \
        --arch=aarch64 \
        org.prismlauncher.PrismLauncher.Extension.spyglass.yml

[group('flatpak')]
[script]
flatpak-refresh-cargo:
    uv run \
        https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py \
        Cargo.lock -o package/cargo-sources.json

    uv run \
        https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py \
        $XWAYLAND_SATELLITE_PATH/Cargo.lock -o package/cargo-sources-xwayland-satellite.json

[group('flatpak')]
flatpak-add-remote:
    flatpak remote-add \
        --if-not-exists \
        --user \
        flathub https://dl.flathub.org/repo/flathub.flatpakrepo

[group('cargo')]
spyglass: cargo-kdl
    cargo build --release --package spyglass

[group('cargo')]
cargo-kdl:
    cargo build --release --package backend-kdl --target wasm32-wasip2

[group('docs')]
docs-serve:
    zensical serve

[group('docs')]
docs-build:
    zensical build

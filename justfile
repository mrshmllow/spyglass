set script-interpreter := ["/usr/bin/env", "nix", "develop", ".#build", "-L", "--command", "bash"]
alias docs := docs-serve
alias c := clippy
alias cf := clippy-fix

default: artifacts

artifacts: flatpak-build-x86 pkg-deb pkg-rpm pkg-arch

[group('flatpak')]
[working-directory('package')]
[script]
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
[script]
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
[script]
flatpak-add-remote:
    flatpak remote-add \
        --if-not-exists \
        --user \
        flathub https://dl.flathub.org/repo/flathub.flatpakrepo

[group('cargo')]
[script("nix", "develop", "--command", "bash")]
spyglass:
    cargo build --release --package spyglass

[group('cargo')]
clippy:
    cargo clippy --release --all-targets

[group('cargo')]
clippy-fix:
    cargo clippy --release --all-targets --fix

[group('cargo')]
test:
    cargo test --workspace

[group('docs')]
[script("nix", "develop", "--command", "bash")]
docs-serve:
    zensical serve

[group('docs')]
[script("nix", "develop", "--command", "bash")]
docs-build:
    zensical build

[private]
[script]
_nfpm format:
    export SPYGLASS_VERSION="$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[0].version')"
    export SPYGLASS_ARCH="$(uname -m)"
    mkdir -p dist
    nfpm package -f package/nfpm.yaml -p "{{ format }}" -t dist/

[private]
[script]
_pkg format:
    GIT_HASH="$(git describe --always --dirty 2>/dev/null || echo unknown)"
    mkdir -p "dist/staging/{{ format }}"
    podman build \
        -f package/Containerfile \
        --target "{{ format }}" \
        --build-arg "GIT_HASH=$GIT_HASH" \
        --build-context "xwayland-satellite=$XWAYLAND_SATELLITE_PATH" \
        --output "type=local,dest=dist/staging/{{ format }}" \
        .
    just _nfpm "{{ format }}"

[group('package')]
pkg: pkg-deb pkg-rpm pkg-arch

[group('package')]
pkg-deb: (_pkg "deb")

[group('package')]
pkg-rpm: (_pkg "rpm")

[group('package')]
pkg-arch: (_pkg "archlinux")

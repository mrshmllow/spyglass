{ inputs, ... }: {
  perSystem =
    {
      config,
      lib,
      craneLib,
      pkgs,
      zensical,
      ...
    }:
    let
      cfg = config.pre-commit;
    in
    {
      # Adapted from
      # https://github.com/cachix/git-hooks.nix/blob/dcf5072734cb576d2b0c59b2ac44f5050b5eac82/flake-module.nix#L66-L78
      devShells.default =
        (craneLib.devShell.override {
          mkShell = pkgs.mkShell.override {
            stdenv = pkgs.stdenvAdapters.useMoldLinker pkgs.clangStdenv;
          };
        })
          {
            packages = lib.flatten [
              cfg.settings.enabledPackages
              cfg.settings.package

              pkgs.cargo-mutants

              pkgs.rust-analyzer
              pkgs.pkg-config
              pkgs.udev
              pkgs.seatd
              pkgs.libxkbcommon
              pkgs.wayland
              pkgs.libX11
              pkgs.libxcb
              pkgs.libdrm
              pkgs.libgbm
              pkgs.libdisplay-info
              pkgs.alsa-lib
              pkgs.mesa-demos

              pkgs.xwayland-satellite

              pkgs.flatpak
              pkgs.flatpak-builder
              (pkgs.python3.withPackages (ps: [
                ps.aiohttp
                ps.tomlkit
                ps.pyyaml
              ]))

              pkgs.just
              pkgs.nfpm
              pkgs.podman
              pkgs.git

              pkgs.uv
              pkgs.python3
              pkgs.git
              pkgs.jq

              zensical
            ];

            env.XWAYLAND_SATELLITE_PATH = "${inputs.xwayland-satellite}";

            shellHook = builtins.concatStringsSep "\n" [
              cfg.installationScript
              ''
                export LD_LIBRARY_PATH="${
                  pkgs.lib.makeLibraryPath [
                    pkgs.libglvnd
                    pkgs.libxkbcommon
                    pkgs.dbus
                  ]
                }:$LD_LIBRARY_PATH"
              ''
            ];
          };
    };
}

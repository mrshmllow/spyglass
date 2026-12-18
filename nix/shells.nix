{ inputs, ... }: {
  perSystem =
    {
      config,
      lib,
      craneLib,
      pkgs,
      self',
      ...
    }:
    let
      cfg = config.pre-commit;

      python = pkgs.python3.override {
        self = python;
        packageOverrides = _: pyPrev: {
          pygments = pyPrev.pygments.overridePythonAttrs (old: {
            patches = (old.patches or [ ]) ++ [
              (pkgs.fetchpatch2 {
                url = "https://patch-diff.githubusercontent.com/raw/pygments/pygments/pull/2936.diff";
                hash = "sha256-Qb5LPpIV5tWG08Fj/EwXFfWRukDOV9zS2FPCAe0QB9E=";
              })
            ];
          });
        };
      };
      zensical = pkgs.zensical.override { python3Packages = python.pkgs; };
    in
    {
      # Adapted from
      # https://github.com/cachix/git-hooks.nix/blob/dcf5072734cb576d2b0c59b2ac44f5050b5eac82/flake-module.nix#L66-L78
      devShells.default = craneLib.devShell {
        packages = lib.flatten [
          cfg.settings.enabledPackages
          cfg.settings.package

          pkgs.cargo-mutants

          pkgs.rust-analyzer
          # Native dependencies for the `comp` binary (smithay/winit).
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

          pkgs.xwayland-satellite

          pkgs.flatpak
          pkgs.flatpak-builder
          (pkgs.python3.withPackages (ps: [
            ps.aiohttp
            ps.tomlkit
            ps.pyyaml
          ]))

          pkgs.just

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
              ]
            }:$LD_LIBRARY_PATH"
          ''
        ];
      };
    };
}

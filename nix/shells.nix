{
  perSystem =
    {
      config,
      lib,
      craneLib,
      pkgs,
      self',
      wasmEnv,
      ...
    }:
    let
      cfg = config.pre-commit;
    in
    {
      devShells.default = craneLib.devShell ({
        packages = lib.flatten [
          cfg.settings.enabledPackages
          cfg.settings.package

          pkgs.cargo-mutants
          pkgs.rust-analyzer
          pkgs.pkg-config
          pkgs.wayland
          pkgs.xwayland-satellite

          pkgs.flatpak
          pkgs.flatpak-builder
          (pkgs.python3.withPackages (ps: [
            ps.aiohttp
            ps.tomlkit
            ps.pyyaml
          ]))

          pkgs.just
        ];

        env = wasmEnv // {
          SPYGLASS_KDL_CWASM = self'.packages.backend-kdl;
          SPYGLASS_LUAU_CWASM = self'.packages.backend-luau;
        };

        shellHook = builtins.concatStringsSep "\n" [
          cfg.installationScript
        ];
      });
    };
}

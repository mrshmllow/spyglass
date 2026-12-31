{
  perSystem =
    {
      craneLib,
      pkgs,
      craneIndividualCrateArgs,
      craneFileSetForCrate,
      self',
      ...
    }:
    let
      spyglass = craneLib.buildPackage (
        craneIndividualCrateArgs
        // {
          pname = "spyglass";
          cargoExtraArgs = "-p spyglass";
          src = craneFileSetForCrate ./.;

          nativeBuildInputs = [
            pkgs.pkg-config
            pkgs.makeWrapper
            pkgs.clang
            pkgs.mold
          ];

          buildInputs = [
            pkgs.libdrm
            pkgs.libgbm
            pkgs.libGL
            pkgs.libxkbcommon
            pkgs.wayland
          ];

          env.SPYGLASS_XKB_SHIM = "${self'.packages.xkb-shim}/lib/libspyglass_xkb_shim.so";

          postInstall = ''
            wrapProgram $out/bin/spyglass \
              --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.xwayland-satellite ]} \
              --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath [ pkgs.dbus ]}
          '';
        }
      );

    in
    {
      checks.spyglass = spyglass;
      packages = {
        inherit spyglass;
        default = spyglass;
      };
    };
}

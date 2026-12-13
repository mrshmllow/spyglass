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
          ];

          buildInputs = [
            pkgs.libdrm
            pkgs.libgbm
            pkgs.libGL
            pkgs.libxkbcommon
            pkgs.wayland
          ];

          env = {
            SPYGLASS_KDL_CWASM = self'.packages.backend-kdl;
            SPYGLASS_LUAU_CWASM = self'.packages.backend-luau;
          };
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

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

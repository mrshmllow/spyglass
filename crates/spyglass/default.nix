{
  perSystem =
    {
      craneLib,
      pkgs,
      craneIndividualCrateArgs,
      craneFileSetForCrate,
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
          ];

          buildInputs = [
            pkgs.libdrm
            pkgs.libgbm
            pkgs.libGL
            pkgs.libxkbcommon
            pkgs.wayland
          ];

          postInstall = ''
            wrapProgram $out/bin/spyglass \
              --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.xwayland-satellite ]}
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

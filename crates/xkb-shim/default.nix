{
  perSystem =
    {
      craneLib,
      craneFileSetForCrate,
      commonArgs,
      ...
    }:
    let
      src = craneLib.cleanCargoSource ../../.;

      craneIndividualCrateArgs = commonArgs // {
        inherit (craneLib.crateNameFromCargoToml { inherit src; }) version;
      };

      xkb-shim = craneLib.buildPackage (
        craneIndividualCrateArgs
        // {
          pname = "libspyglass-xkb-shim";
          cargoExtraArgs = "-p xkb-shim";
          src = craneFileSetForCrate ./.;
        }
      );

    in
    {
      checks = { inherit xkb-shim; };
      packages = { inherit xkb-shim; };
    };
}

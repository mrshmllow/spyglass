{
  perSystem =
    {
      craneLib,
      craneIndividualCrateArgs,
      craneFileSetForCrate,
      ...
    }:
    let
      precompile-wasm = craneLib.buildPackage (
        craneIndividualCrateArgs
        // {
          pname = "precompile-wasm";
          cargoExtraArgs = "-p precompile-wasm";
          src = craneFileSetForCrate ./.;
          meta.mainProgram = "precompile-wasm";
        }
      );
    in
    {
      checks.precompile-wasm = precompile-wasm;
      packages.precompile-wasm = precompile-wasm;
    };
}

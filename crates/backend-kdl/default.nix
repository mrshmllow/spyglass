{
  perSystem =
    {
      config,
      lib,
      craneLib,
      pkgs,
      craneIndividualCrateArgs,
      craneFileSetForCrate,
      self',
      ...
    }:
    let
      backend-kdl = craneLib.buildPackage (
        craneIndividualCrateArgs
        // {
          pname = "backend-kdl";
          cargoExtraArgs = "-p backend-kdl";
          src = craneFileSetForCrate ./.;

          env = {
            PROFILE = "wasm-release";
            CARGO_BUILD_TARGET = "wasm32-wasip2";
            CARGO_TARGET_WASM32_WASIP2_RUNNER = lib.getExe pkgs.wasmtime;
            XDG_CACHE_HOME = "/build/cache";
          };

          doCheck = false;

          nativeCheckInputs = [ pkgs.wasmtime ];
        }

      );

      guest-cwasm = pkgs.runCommand "guest.cwasm" { } ''
        ${lib.getExe self'.packages.precompile-wasm} ${backend-kdl}/lib/backend_kdl.wasm $out
      '';

    in
    {
      checks.backend-kdl = backend-kdl;
      packages.backend-kdl = guest-cwasm;
    };
}

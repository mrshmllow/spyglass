{
  perSystem =
    {
      lib,
      craneLib,
      pkgs,
      craneIndividualCrateArgs,
      craneFileSetForCrate,
      self',
      ...
    }:
    let
      backend-luau = craneLib.buildPackage (
        craneIndividualCrateArgs
        // {
          pname = "backend-luau";
          cargoExtraArgs = "-p backend-luau";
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
        ${lib.getExe self'.packages.precompile-wasm} ${backend-luau}/lib/backend_luau.wasm $out
      '';

    in
    {
      checks.backend-lua = backend-luau;
      packages.backend-lua = guest-cwasm;
    };
}

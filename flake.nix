{
  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    treefmt-nix.url = "github:numtide/treefmt-nix";
    git-hooks.url = "github:cachix/git-hooks.nix";
    flake-compat.url = "https://git.lix.systems/lix-project/flake-compat/archive/main.tar.gz";
    crane.url = "github:ipetkov/crane";
    fenix = {
      url = "github:nix-community/fenix";
      # inputs.nixpkgs.follows = "nixpkgs";
    };

    advisory-db = {
      url = "github:rustsec/advisory-db";
      flake = false;
    };
  };

  outputs =
    inputs@{
      flake-parts,
      git-hooks,
      treefmt-nix,
      crane,
      advisory-db,
      ...
    }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [
        git-hooks.flakeModule
        treefmt-nix.flakeModule
        ./nix/hooks.nix
        ./nix/fmt.nix
        ./nix/shells.nix
        ./crates/backend-kdl
        ./crates/spyglass
        ./crates/precompile-wasm
      ];
      systems = [ "x86_64-linux" ];
      perSystem =
        {
          pkgs,
          inputs',
          craneLib,
          lib,
          ...
        }:
        let
          rustToolchain = inputs'.fenix.packages.combine [
            inputs'.fenix.packages.complete.toolchain
            inputs'.fenix.packages.targets.wasm32-wasip2.latest.rust-std
            inputs'.fenix.packages.targets.aarch64-unknown-linux-gnu.latest.rust-std
          ];

          src = craneLib.cleanCargoSource ./.;

          commonArgs = {
            inherit src;
            strictDeps = true;

            nativeBuildInputs = [
              pkgs.pkg-config
            ];

            buildInputs = [
              pkgs.wayland
            ];
          };

          cargoArtifacts = craneLib.buildDepsOnly commonArgs;

        in
        {
          _module.args = {
            inherit rustToolchain;

            craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;

            craneIndividualCrateArgs = commonArgs // {
              inherit cargoArtifacts;
              inherit (craneLib.crateNameFromCargoToml { inherit src; }) version;
            };

            craneFileSetForCrate =
              crate:
              lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [
                  ./Cargo.toml
                  ./Cargo.lock
                  ./wit
                  (craneLib.fileset.commonCargoSources ./crates/backend-kdl)
                  (craneLib.fileset.commonCargoSources ./crates/spyglass)
                  (craneLib.fileset.commonCargoSources ./crates/precompile-wasm)
                  (craneLib.fileset.commonCargoSources ./crates/wasm-config)
                  (craneLib.fileset.commonCargoSources crate)
                  ./spyglass.webp
                ];
              };
          };

          checks = {
            clippy = craneLib.cargoClippy (
              commonArgs
              // {
                inherit cargoArtifacts;
                cargoClippyExtraArgs = "--all-targets -- --deny warnings";
              }
            );

            cargo-doc = craneLib.cargoDoc (
              commonArgs
              // {
                inherit cargoArtifacts;
              }
            );

            cargo-audit = craneLib.cargoAudit {
              inherit src advisory-db;
            };

            cargo-deny = craneLib.cargoDeny {
              inherit src;
            };

          };
        };
    };
}

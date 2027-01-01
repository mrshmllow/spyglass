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

    xwayland-satellite.url = "github:Supreeeme/xwayland-satellite/v0.8.3";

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
        ./crates/spyglass
        ./crates/xkb-shim
        ./docs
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
            inputs'.fenix.packages.targets.aarch64-unknown-linux-gnu.latest.rust-std
          ];

          src = craneLib.cleanCargoSource ./.;

          commonArgs = {
            inherit src;
            strictDeps = true;

            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.clang
              pkgs.mold
            ];

            buildInputs = [
              pkgs.wayland
            ];

            preBuild = ''
              mkdir -p "$CARGO_HOME/registry/src"
              for d in "$cargoVendorDir"/*/; do
                ln -sfn "''${d%/}" "$CARGO_HOME/registry/src/index.crates.io-$(basename "$d")"
              done
            '';
          };

          cargoArtifacts = craneLib.buildDepsOnly commonArgs;

          python = pkgs.python3.override {
            self = python;
            packageOverrides = _: pyPrev: {
              pygments = pyPrev.pygments.overridePythonAttrs (old: {
                patches = (old.patches or [ ]) ++ [
                  (pkgs.fetchpatch2 {
                    url = "https://patch-diff.githubusercontent.com/raw/pygments/pygments/pull/2936.diff";
                    hash = "sha256-Qb5LPpIV5tWG08Fj/EwXFfWRukDOV9zS2FPCAe0QB9E=";
                  })
                ];
              });
            };
          };
          zensical = pkgs.zensical.override { python3Packages = python.pkgs; };

          craneFileSetForCrate =
            crate:
            lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                (craneLib.fileset.commonCargoSources ./crates/backend-kdl)
                (craneLib.fileset.commonCargoSources ./crates/spyglass)
                (craneLib.fileset.commonCargoSources ./crates/hermes)
                (craneLib.fileset.commonCargoSources ./crates/xkb-shim)
                (craneLib.fileset.commonCargoSources crate)
                ./assets
                ./gpu
              ];
            };
        in
        {
          _module.args = {
            inherit
              rustToolchain
              zensical
              craneFileSetForCrate
              commonArgs
              ;

            craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;

            craneIndividualCrateArgs = commonArgs // {
              inherit cargoArtifacts;
              inherit (craneLib.crateNameFromCargoToml { inherit src; }) version;
            };
          };

          checks = {
            clippy = craneLib.cargoClippy (
              commonArgs
              // {
                inherit cargoArtifacts;
                src = craneFileSetForCrate ./.;
                cargoClippyExtraArgs = "--all-targets -- --deny warnings";
              }
            );

            cargo-doc = craneLib.cargoDoc (
              commonArgs
              // {
                inherit cargoArtifacts;
                src = craneFileSetForCrate ./.;
              }
            );

            cargo-audit = craneLib.cargoAudit {
              inherit src advisory-db;
            };

          };
        };
    };
}

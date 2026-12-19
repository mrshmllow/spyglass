{
  perSystem =
    {
      craneLib,
      lib,
      pkgs,
      craneIndividualCrateArgs,
      craneFileSetForCrate,
      self',
      zensical,
      ...
    }:
    let
      docs =
        pkgs.runCommand "docs"
          {
            src = lib.fileset.toSource {
              root = ../.;
              fileset = lib.fileset.unions [
                ../zensical.toml
                ../docs
              ];
            };
          }
          ''
            export HOME=$TMPDIR
            cp -r --no-preserve=mode $src $TMPDIR/work
            cd $TMPDIR/work
            ${lib.getExe zensical} build --clean
            mkdir -p $out
            cp -r site/. $out
          '';

    in
    {
      packages.docs = docs;
    };
}

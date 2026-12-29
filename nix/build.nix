{
  lib,
  pkgs,
  craneLib,
}:
let
  version = (lib.importTOML ../Cargo.toml).package.version;
  # Cargo.lock with ai's own version zeroed, for the dependencies' build.
  lockUnversioned =
    let
      text = builtins.unsafeDiscardStringContext (builtins.readFile ../Cargo.lock);
      entry = v: ''
        name = "ai-tools"
        version = "${v}"'';
      zeroed = builtins.replaceStrings [ (entry version) ] [ (entry "0.0.0") ] text;
    in
    assert lib.assertMsg (zeroed != text) "flake.nix: Cargo.lock has no ai-tools ${version}";
    builtins.toFile "Cargo.lock" zeroed;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      # tests/plugin_prompts.rs reads these.
      ../plugins/claude/prompts
      ../plugins/claude/hooks/register.ts
      ../src
      ../tests
      ../tools/convert
      # Built into the program: `ai --notices` prints it.
      ../THIRD-PARTY-NOTICES.txt
      (lib.fileset.maybeMissing ../spec)
    ];
  };
  common = {
    inherit src;
    pname = "ai";
    cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };
    strictDeps = true;
    nativeBuildInputs = [ pkgs.pkg-config ];
    # aws-lc-sys, rustls' crypto (via genai's reqwest), links the AWS-LC pkg-config finds.
    buildInputs = [ pkgs.aws-lc ];
  };
  # The dependencies, built once for the package and the checks. Their build sees ai as
  # version 0.0.0, in Cargo.toml and in Cargo.lock, so a release reuses it. pname, version
  # and cargoVendorDir are given, so that evaluation reads nothing back from a build.
  cargoArtifacts = craneLib.buildDepsOnly (
    common
    // {
      src = null;
      version = "0.0.0";
      dummySrc = craneLib.mkDummySrc {
        src = lib.fileset.toSource {
          root = ../.;
          fileset = lib.fileset.union ../Cargo.toml (
            lib.fileset.fileFilter (file: file.name == "Cargo.toml") ../crates
          );
        };
        cargoLock = lockUnversioned;
        cleanCargoTomlFilter =
          path:
          craneLib.filters.cargoTomlDefault path
          &&
            path != [
              "package"
              "version"
            ];
      };
    }
  );
in
{
  inherit
    src
    common
    version
    cargoArtifacts
    ;
}

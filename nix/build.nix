{
  lib,
  pkgs,
  craneLib,
}:
let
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
    strictDeps = true;
    nativeBuildInputs = [ pkgs.pkg-config ];
    # aws-lc-sys, rustls' crypto (via genai's reqwest), links the AWS-LC pkg-config finds.
    buildInputs = [ pkgs.aws-lc ];
  };
  # The dependencies, built once for the package and the checks. A new version in Cargo.toml
  # builds them again.
  cargoArtifacts = craneLib.buildDepsOnly common;
in
{
  inherit
    src
    common
    cargoArtifacts
    ;
}

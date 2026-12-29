{
  lib,
  craneLib,
}:
let
  common = {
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
        ../spec
      ];
    };
    pname = "ai";
  };
in
{
  inherit common;
  # The dependencies, built once for the package and the checks. A new version in Cargo.toml
  # builds them again.
  cargoArtifacts = craneLib.buildDepsOnly common;
  # The same dependencies in the dev profile, for the tests and clippy.
  devCargoArtifacts = craneLib.buildDepsOnly (common // { CARGO_PROFILE = "dev"; });
}

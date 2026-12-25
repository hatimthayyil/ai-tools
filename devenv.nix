{
  pkgs,
  lib,
  config,
  inputs,
  ...
}:

{
  # https://devenv.sh/packages/
  packages = [
    pkgs.cargo-insta
    pkgs.cargo-machete
    pkgs.git-cliff
    pkgs.restic
  ];

  # The compiler cache.
  imports = [ ./nix/kache.nix ];

  # https://devenv.sh/languages/
  # languages.rust comes from dev/envs/rust (devenv.yaml).

  # https://devenv.sh/scripts/
  scripts.crap = {
    description = "Coverage of the tests, then CRAP scores; arguments go to cargo crap";
    exec = ''
      set -euo pipefail
      cd "$DEVENV_ROOT"
      out=/hatimthayyil/tmp/cargo-crap-report
      export CARGO_TARGET_DIR=/hatimthayyil/tmp/ai-tools-cov
      mkdir -p "$out"
      cargo llvm-cov nextest --ignore-run-fail --lcov --output-path "$out/lcov.info"
      cargo crap --lcov "$out/lcov.info" --exclude 'ai/**' --format markdown --output "$out/crap.md"
      cargo crap --lcov "$out/lcov.info" --exclude 'ai/**' "$@"
    '';
  };

  # https://devenv.sh/tests/
  enterTest = ''
    cargo nextest run
  '';

  # See full reference at https://devenv.sh/reference/options/
}

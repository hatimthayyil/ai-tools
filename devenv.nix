{
  pkgs,
  lib,
  config,
  inputs,
  ...
}:

let
  # libghostty-vt for the desktop app's workspace (app/), from the nixpkgs that flake.lock pins, so
  # that the shell and the flake share one build of it rather than one per Zig. Its dev output
  # holds the static archive, headers and pkg-config files: 9 MB with its closure, no Zig.
  flakeLock = lib.importJSON ./flake.lock;
  flakePkgs = import (builtins.fetchTree flakeLock.nodes.${flakeLock.nodes.root.inputs.nixpkgs}.locked) {
    inherit (pkgs.stdenv.hostPlatform) system;
    config = { };
    overlays = [ ];
  };
  libghostty-vt = flakePkgs.callPackage ./nix/libghostty-vt.nix { };
in
{
  # https://devenv.sh/basics/
  # env.GREET = "devenv";

  # https://devenv.sh/packages/
  # packages = [ pkgs.git ];
  packages = [
    pkgs.cargo-insta
    pkgs.cargo-machete
    pkgs.git-cliff
    pkgs.restic
    # `cargo build` and `cargo test` in app/ link the library pkg-config finds here.
    pkgs.pkg-config
    libghostty-vt.dev
  ];

  # The compiler cache.
  imports = [ ./nix/kache.nix ];

  # https://devenv.sh/languages/
  # languages.rust comes from dev/envs/rust (devenv.yaml).

  # https://devenv.sh/processes/
  # processes.dev.exec = "${lib.getExe pkgs.watchexec} -n -- ls -la";

  # https://devenv.sh/services/
  # services.postgres.enable = true;

  # https://devenv.sh/scripts/
  # scripts.hello.exec = ''
  #   echo hello from $GREET
  # '';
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

  # https://devenv.sh/basics/
  # enterShell = ''
  #   hello         # Run scripts directly
  #   git --version # Use packages
  # '';

  # https://devenv.sh/tasks/
  # tasks = {
  #   "myproj:setup".exec = "mytool build";
  #   "devenv:enterShell".after = [ "myproj:setup" ];
  # };

  # https://devenv.sh/tests/
  enterTest = ''
    cargo nextest run
  '';

  # https://devenv.sh/git-hooks/
  # git-hooks.hooks.shellcheck.enable = true;

  # See full reference at https://devenv.sh/reference/options/
}

{
  pkgs,
  lib,
  config,
  inputs,
  ...
}:

let
  needsClaude = ''
    command -v claude >/dev/null || {
      echo "claude (Claude Code) is not on the PATH; the plugin's checks run with it" >&2
      exit 1
    }
  '';
in
{
  # https://devenv.sh/packages/
  packages = [
    pkgs.git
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

  # https://devenv.sh/integrations/treefmt/
  treefmt = {
    enable = true;
    # Found from the folder treefmt runs in, so that a linked worktree formats its own files.
    config.projectRootFile = "devenv.nix";
    config.programs = {
      nixfmt.enable = true;
      rustfmt = {
        enable = true;
        package = config.languages.rust.toolchainPackage;
      };
    };
  };

  # https://devenv.sh/git-hooks/
  # While a hook runs, prek takes the uncommitted changes that are not in the commit off the disk,
  # those of other sessions too. Only what finishes at once belongs here, which leaves out clippy.
  git-hooks.hooks.treefmt.enable = true;

  # https://devenv.sh/tasks/
  # `devenv test` runs the tests, and nothing else.
  tasks = {
    # By default devenv formats every file on shell entry, and runs the git hooks on every file in
    # `devenv test`. Sessions share the checkout, so files are formatted at commit only.
    "devenv:treefmt:run".before = lib.mkForce [ ];
    "devenv:git-hooks:run".before = lib.mkForce [ ];

    # Linked worktrees share one installed hook, and it names the checkout that installed it. In a
    # linked worktree `.git` is a file: leave the hook to the main checkout, which stays.
    "devenv:git-hooks:install".status = ''test -f "$DEVENV_ROOT/.git"'';

    "test:cli" = {
      description = "The CLI's tests";
      before = [ "devenv:enterTest" ];
      cwd = config.devenv.root;
      exec = "cargo nextest run --locked";
      showOutput = true;
    };
    "test:plugin" = {
      description = "The Claude Code plugin's tests; needs claude on the PATH";
      before = [ "devenv:enterTest" ];
      cwd = config.devenv.root;
      exec = needsClaude + "claude plugin test plugins/claude";
    };
  };

  # See full reference at https://devenv.sh/reference/options/
}

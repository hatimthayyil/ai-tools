{
  pkgs,
  lib,
  config,
  inputs,
  ...
}:

let
  # The specifications, as paths within spec/. One task each, so a failure names its file.
  specs = lib.optionals (builtins.pathExists ./spec) (
    map (lib.removePrefix "${toString ./spec}/") (
      lib.filter (lib.hasSuffix ".qnt") (map toString (lib.filesystem.listFilesRecursive ./spec))
    )
  );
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
    pkgs.mermaid-cli
    (pkgs.callPackage ./nix/plantuml.nix { })
    (pkgs.callPackage ./nix/likec4.nix { })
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

  scripts.architecture = {
    description = "Opens the model of the system, spec/architecture, in the browser";
    exec = ''exec likec4 start "$DEVENV_ROOT/spec/architecture" "$@"'';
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
  # `devenv tasks run lint` runs the lints, type checks and formatting checks, and changes no file.
  tasks = {
    # By default devenv formats every file on shell entry, and runs the git hooks on every file in
    # `devenv test`. Sessions share the checkout, so files are formatted at commit only.
    "devenv:treefmt:run".before = lib.mkForce [ ];
    "devenv:git-hooks:run".before = lib.mkForce [ ];

    # Linked worktrees share one installed hook, and it names the checkout that installed it. In a
    # linked worktree `.git` is a file: leave the hook to the main checkout, which stays.
    "devenv:git-hooks:install".status = ''test -f "$DEVENV_ROOT/.git"'';

    "test:cli" = {
      description = "The tests of the CLI and its crates";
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

    "lint:cli" = {
      description = "Clippy on the CLI and its crates; a warning fails";
      cwd = config.devenv.root;
      exec = "cargo clippy --locked --all-targets -- --deny warnings";
    };
    "lint:dependencies" = {
      description = "Unused dependencies, of the CLI and its crates";
      cwd = config.devenv.root;
      exec = "cargo machete";
    };
    "lint:plugin" = {
      description = "Type check of the plugin and its tests, and check of the manifests; needs claude on the PATH";
      cwd = config.devenv.root;
      exec = needsClaude + ''
        claude plugin validate --strict plugins/claude
        claude plugin validate --strict plugins
      '';
    };

    # The formatters' own check modes, because treefmt has none: its --fail-on-change and --ci write
    # the files first. A commit made without the hook, such as `but amend`, is caught here.
    "lint:format:rust" = {
      description = "Formatting of the Rust files";
      cwd = config.devenv.root;
      exec = "cargo fmt --all --check";
    };
    "lint:format:nix" = {
      description = "Formatting of the Nix files";
      cwd = config.devenv.root;
      exec = ''
        git ls-files -z '*.nix' |
          xargs -0 ${lib.getExe config.treefmt.config.build.programs.nixfmt} --check
      '';
    };

    # Neither a test nor a lint: it builds the package and its checks in the Nix sandbox.
    "package:check" = {
      description = "Builds the Nix package and runs the flake's checks";
      cwd = config.devenv.root;
      exec = "nix flake check";
    };
  }
  // lib.listToAttrs (
    map (
      spec:
      lib.nameValuePair "lint:spec:${lib.replaceStrings [ "/" ] [ "-" ] (lib.removeSuffix ".qnt" spec)}" {
        description = "Type check of spec/${spec}";
        cwd = config.devenv.root;
        exec = "quint typecheck spec/${spec}";
      }
    ) specs
  );

  # See full reference at https://devenv.sh/reference/options/
}

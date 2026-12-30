# `ai` and its checks built by crate2nix: one derivation for each crate. ../Cargo.nix is generated
# from Cargo.lock by .github/workflows/generate.yml.
{
  lib,
  pkgs,
  crate2nix,
  quint,
  # The package that crane builds.
  ai,
}:
let
  root = ../.;
  source =
    files:
    lib.fileset.toSource {
      inherit root;
      fileset = lib.fileset.unions files;
    };

  cargoNix = pkgs.callPackage ../Cargo.nix {
    crate2nixLib = {
      cargoNixLib = import "${crate2nix}/crate2nix/templates/nix/crate2nix/lib.nix";
    };
    crate2nixConfig = {
      baseConfig = "0.16";
      # The tests in the release profile, as crane builds them, so that both compile the same.
      testCargoProfile = null;

      # nixpkgs links its own SQLite. rusqlite's `bundled` compiles the crate's.
      defaultCrateOverrides = pkgs.defaultCrateOverrides // {
        libsqlite3-sys = _: { };
      };

      localCrates = {
        checks.clippy = {
          enable = true;
          tests = true;
        };
        test = {
          engine = "nextest";
          run."*" = {
            inputs = [
              pkgs.git
              pkgs.cacert
              pkgs.restic
              quint
            ];
            # cargo gives a test the [env] of .cargo/config.toml. crate2nix gives it to the
            # compiler alone.
            env = lib.mapAttrs (_: v: v.value) (lib.importTOML ../.cargo/config.toml).env;
          };
        };
      };

      # A crate sees its own folder alone. What it reads beyond that is named here.
      crates.ai-tools = {
        src = source [
          ../Cargo.toml
          ../src
          ../tools/convert
          ../THIRD-PARTY-NOTICES.txt
        ];
        test.build = {
          src = lib.mkForce (source [
            ../Cargo.toml
            ../src
            ../tests
            ../tools/convert
            ../THIRD-PARTY-NOTICES.txt
            ../plugins/claude/prompts
            ../plugins/claude/hooks/register.ts
            ../spec
          ]);
          # tests/memory.rs reads this variable of cargo's.
          env.CARGO_TARGET_TMPDIR = "/tmp/cargo-target-tmp";
        };
      };
      crates.ai-core.test.build = {
        src = source [
          ../crates/ai-core
          ../spec
        ];
        workspaceMember = "crates/ai-core";
      };
      crates.app-core.test.build = {
        src = source [
          ../crates/app-core
          ../spec
        ];
        workspaceMember = "crates/app-core";
      };
    };
  };

  members = lib.attrValues cargoNix.workspaceMembers;
  # Every crate below ours, for the package and for the tests.
  dependencies = lib.unique (
    lib.concatMap (crate: crate.completeDeps ++ crate.completeBuildDeps) (
      lib.concatMap (member: [
        member.build
        member.testBuildOnly
      ]) members
    )
  );
  isLocal = crate: lib.elem crate.crateName (lib.attrNames cargoNix.workspaceMembers);
in
{
  inherit cargoNix;

  # The crates that are not ours, in one folder of links.
  dependencies = pkgs.linkFarm "ai-dependencies" (
    map (crate: {
      name = builtins.unsafeDiscardStringContext (baseNameOf crate);
      path = crate;
    }) (lib.filter (crate: !isLocal crate) dependencies)
  );

  # The package as nix/package.nix describes it: its commit, wrapper, completions and manual pages.
  package = cargoNix.workspaceMembers.ai-tools.build.overrideAttrs (old: {
    inherit (ai) AI_COMMIT AI_COMMIT_DATE postInstall;
    nativeBuildInputs = old.nativeBuildInputs ++ [
      pkgs.makeBinaryWrapper
      pkgs.installShellFiles
    ];
    meta.mainProgram = "ai";
  });

  checks = cargoNix.checks;
}

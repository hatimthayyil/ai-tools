{
  description = "ai: memory, threads and transcript backup for AI coding agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    dev.url = "github:hatimthayyil/dev";
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      dev,
    }:
    let
      inherit (nixpkgs) lib;
      forAllSystems = lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      version = (lib.importTOML ./Cargo.toml).package.version;
      # Cargo.lock with ai's own version zeroed, for the dependencies' build.
      lockUnversioned =
        let
          text = builtins.unsafeDiscardStringContext (builtins.readFile ./Cargo.lock);
          entry = v: ''
            name = "ai-tools"
            version = "${v}"'';
          zeroed = builtins.replaceStrings [ (entry version) ] [ (entry "0.0.0") ] text;
        in
        assert lib.assertMsg (zeroed != text) "flake.nix: Cargo.lock has no ai-tools ${version}";
        builtins.toFile "Cargo.lock" zeroed;
      perSystem =
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          craneLib = crane.mkLib pkgs;
          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./crates
              # tests/plugin_prompts.rs reads these.
              ./plugins/claude/prompts
              ./plugins/claude/hooks/register.ts
              ./src
              ./tests
              ./tools/convert
              # Built into the program: `ai --notices` prints it.
              ./THIRD-PARTY-NOTICES.txt
              (lib.fileset.maybeMissing ./spec)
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
                  root = ./.;
                  fileset = lib.fileset.union ./Cargo.toml (
                    lib.fileset.fileFilter (file: file.name == "Cargo.toml") ./crates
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
          ai = craneLib.buildPackage (
            common
            // {
              inherit version cargoArtifacts;
              # `ai --version` prints the commit and its date. They are set here alone, so a new
              # commit rebuilds this crate but not the dependencies or the checks. The date is the
              # commit's, not the build's, so the build stays reproducible.
              AI_COMMIT = self.shortRev or self.dirtyShortRev or "unknown";
              AI_COMMIT_DATE =
                let
                  d = self.lastModifiedDate or null;
                in
                if d == null then
                  "unknown"
                else
                  "${builtins.substring 0 4 d}-${builtins.substring 4 2 d}-${builtins.substring 6 2 d}";
              # checks.tests runs the tests.
              doCheck = false;
              nativeBuildInputs = common.nativeBuildInputs ++ [
                pkgs.makeBinaryWrapper
                pkgs.installShellFiles
              ];
              # git: ai commits ~/ai with it and runs git gc there. restic: ai backup runs it. A git or
              # restic of the user's own on PATH comes first.
              postInstall = ''
                mkdir -p $out/share/ai
                cp -r --no-preserve=mode ${./plugins} $out/share/ai/plugins
                # The notices that a copy of the program must come with, for the word tables in it.
                mkdir -p $out/share/doc/ai
                cp --no-preserve=mode ${./THIRD-PARTY-NOTICES.txt} \
                  $out/share/doc/ai/THIRD-PARTY-NOTICES.txt
                installShellCompletion --cmd ai \
                  --bash <($out/bin/ai completions bash) \
                  --fish <($out/bin/ai completions fish) \
                  --zsh <($out/bin/ai completions zsh)
                mkdir man-pages
                $out/bin/ai man man-pages
                installManPage man-pages/*
                wrapProgram $out/bin/ai --suffix PATH : ${
                  lib.makeBinPath [
                    pkgs.gitMinimal
                    pkgs.restic
                  ]
                }
              '';
              nativeInstallCheckInputs = [ pkgs.versionCheckHook ];
              doInstallCheck = true;
              postInstallCheck = ''
                test -f $out/share/ai/plugins/.claude-plugin/marketplace.json
                test -f $out/share/ai/plugins/claude/.claude-plugin/plugin.json
                test -f $out/share/ai/plugins/claude/prompts/recall.txt
                test -f $out/share/ai/plugins/claude/prompts/fold-pair.txt
                test -f $out/share/ai/plugins/.agents/plugins/marketplace.json
                test -f $out/share/ai/plugins/codex/.codex-plugin/plugin.json
                test -f $out/share/doc/ai/THIRD-PARTY-NOTICES.txt
              '';
              meta = {
                description = "Memory, threads and transcript backup for AI coding agents";
                homepage = "https://github.com/hatimthayyil/ai-tools";
                # ai's own licence, then that of Datastar and those of the data in the word tables, all
                # built into it. Their notices are in THIRD-PARTY-NOTICES.txt. The last are plain sets:
                # lib.licenses has no attribute for most of them, and nixpkgs 25.11 has none for WordNet
                # either.
                license = [
                  lib.licenses.asl20
                  lib.licenses.mit
                  {
                    shortName = "bsdMarkModifications";
                    spdxId = "BSD-Mark-Modifications";
                    fullName = "BSD Mark Modifications License";
                    url = "https://spdx.org/licenses/BSD-Mark-Modifications.html";
                    free = true;
                  }
                  {
                    shortName = "wordnet";
                    spdxId = "WordNet";
                    fullName = "WordNet License";
                    url = "https://spdx.org/licenses/WordNet.html";
                    free = true;
                  }
                  {
                    shortName = "esdb";
                    spdxId = "LicenseRef-ESDB";
                    fullName = "English Speller Database notice";
                    url = "https://github.com/hatimthayyil/ai-tools/blob/main/THIRD-PARTY-NOTICES.txt";
                    free = true;
                  }
                  {
                    shortName = "varcon";
                    spdxId = "LicenseRef-VarCon";
                    fullName = "VarCon word list notice";
                    url = "https://github.com/hatimthayyil/ai-tools/blob/main/THIRD-PARTY-NOTICES.txt";
                    free = true;
                  }
                ];
                mainProgram = "ai";
                platforms = lib.platforms.unix;
              };
            }
          );
          # cacert: the API backend's HTTP client loads the system's CA certificates, even in tests.
          tests = craneLib.cargoNextest (
            common
            // {
              inherit version cargoArtifacts;
              nativeCheckInputs = [
                pkgs.git
                pkgs.cacert
                pkgs.restic
                dev.packages.${system}.quint
              ];
            }
          );
          fmt = craneLib.cargoFmt (
            common
            // {
              inherit version;
              cargoExtraArgs = "--all";
            }
          );
          clippy = craneLib.cargoClippy (
            common
            // {
              inherit version cargoArtifacts;
              cargoClippyExtraArgs = "--all-targets -- --deny warnings";
            }
          );
          machete = pkgs.runCommand "ai-machete" { nativeBuildInputs = [ pkgs.cargo-machete ]; } ''
            cargo-machete ${src}
            touch $out
          '';
        in
        {
          packages = {
            inherit ai;
            default = ai;
          };
          checks = {
            inherit
              tests
              fmt
              clippy
              machete
              ;
          };
        };
    in
    {
      packages = forAllSystems (system: (perSystem system).packages);

      checks = forAllSystems (system: (perSystem system).checks);

      homeModules.default = import ./nix/home.nix self;
    };
}

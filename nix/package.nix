{
  self,
  lib,
  pkgs,
  craneLib,
  common,
  version,
  cargoArtifacts,
}:
craneLib.buildPackage (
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
      cp -r --no-preserve=mode ${../plugins} $out/share/ai/plugins
      # The notices that a copy of the program must come with, for the word tables in it.
      mkdir -p $out/share/doc/ai
      cp --no-preserve=mode ${../THIRD-PARTY-NOTICES.txt} \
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
)

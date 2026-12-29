{
  self,
  lib,
  pkgs,
  craneLib,
  common,
  cargoArtifacts,
}:
craneLib.buildPackage (
  common
  // {
    inherit cargoArtifacts;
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
    meta.mainProgram = "ai";
  }
)

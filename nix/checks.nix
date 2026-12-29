{
  pkgs,
  craneLib,
  quint,
  common,
  devCargoArtifacts,
}:
{
  # cacert: the API backend's HTTP client loads the system's CA certificates, even in tests.
  tests = craneLib.cargoNextest (
    common
    // {
      cargoArtifacts = devCargoArtifacts;
      CARGO_PROFILE = "dev";
      nativeCheckInputs = [
        pkgs.git
        pkgs.cacert
        pkgs.restic
        quint
      ];
    }
  );
  fmt = craneLib.cargoFmt common;
  clippy = craneLib.cargoClippy (
    common
    // {
      cargoArtifacts = devCargoArtifacts;
      CARGO_PROFILE = "dev";
      cargoClippyExtraArgs = "--all-targets -- --deny warnings";
    }
  );
  machete = pkgs.runCommand "ai-machete" { nativeBuildInputs = [ pkgs.cargo-machete ]; } ''
    cargo-machete ${common.src}
    touch $out
  '';
}

{
  pkgs,
  craneLib,
  quint,
  common,
  cargoArtifacts,
}:
{
  # cacert: the API backend's HTTP client loads the system's CA certificates, even in tests.
  tests = craneLib.cargoNextest (
    common
    // {
      inherit cargoArtifacts;
      nativeCheckInputs = [
        pkgs.git
        pkgs.cacert
        pkgs.restic
        # crates/ai-server rebuilds a store with the script that an export carries.
        pkgs.sqlite
        quint
      ];
    }
  );
  fmt = craneLib.cargoFmt common;
  clippy = craneLib.cargoClippy (
    common
    // {
      inherit cargoArtifacts;
      cargoClippyExtraArgs = "--all-targets -- --deny warnings";
    }
  );
  machete = pkgs.runCommand "ai-machete" { nativeBuildInputs = [ pkgs.cargo-machete ]; } ''
    cargo-machete ${common.src}
    touch $out
  '';
}

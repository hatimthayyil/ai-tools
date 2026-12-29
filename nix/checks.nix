{
  pkgs,
  craneLib,
  dev,
  system,
  src,
  common,
  version,
  cargoArtifacts,
}:
let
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
  inherit
    tests
    fmt
    clippy
    machete
    ;
}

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
  spec = pkgs.runCommand "ai-spec" { nativeBuildInputs = [ quint ]; } ''
    find ${../spec} -name '*.qnt' -print0 >specs
    if [[ ! -s specs ]]; then
      echo "no .qnt file in spec" >&2
      exit 1
    fi
    xargs -0 -n1 -P"$NIX_BUILD_CORES" \
      sh -c 'quint typecheck "$1" || { echo "failed: $1"; exit 1; }' sh <specs
    touch $out
  '';
  # CI builds with flake.lock, the development shell with devenv.lock.
  dev-pin =
    let
      rev = lock: (pkgs.lib.importJSON lock).nodes.dev.locked.rev;
      flake = rev ../flake.lock;
      devenv = rev ../devenv.lock;
    in
    pkgs.runCommand "ai-dev-pin" { } ''
      if [[ ${flake} != ${devenv} ]]; then
        echo "dev is at ${flake} in flake.lock and at ${devenv} in devenv.lock."
        echo "To give flake.lock the commit in devenv.lock, run:"
        echo "  nix flake lock --override-input dev github:hatimthayyil/dev/${devenv}"
        exit 1
      fi >&2
      touch $out
    '';
}

{
  pkgs,
  craneLib,
  quint,
  common,
  cargoArtifacts,
}:
let
  # Experiment: restic with the key derivation of its own tests, to see what the real one costs.
  restic-cheap = pkgs.restic.overrideAttrs (old: {
    postPatch = (old.postPatch or "") + ''
      substituteInPlace internal/repository/key.go \
        --replace-fail 'var params *crypto.Params' 'var params = &crypto.Params{N: 128, R: 1, P: 1}'
    '';
    doCheck = false;
  });
  junit = pkgs.writeText "junit.toml" ''
    [profile.default.junit]
    path = "junit.xml"
  '';
in
{
  inherit restic-cheap;
  inherit (pkgs) restic bpftrace;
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
      # Experiment. The first run is the real check, with two reports added: --timings writes when
      # each compiler call started and ended, JUnit when each test did.
      cargoNextestExtraArgs = "--timings --tool-config-file timing:${junit}";
      preCheck = ''
        timing=$out/timing
        mkdir -p $timing
        mark() { echo "$EPOCHREALTIME $1" | tee -a $timing/marks; }
        tests() {
          mark "$1 start"
          cargo nextest run --cargo-profile release --no-fail-fast \
            --tool-config-file timing:${junit} || echo "$1 FAILED"
          mark "$1 end"
          cp target/nextest/default/junit.xml $timing/junit-$1.xml
        }
        mark "check start"
      '';
      # Everything below comes after the real check has ended.
      postCheck = ''
        mark "check end"
        cp target/nextest/default/junit.xml $timing/junit-check.xml
        cp target/cargo-timings/cargo-timing.html $timing/compile-check.html || ls -R target/cargo-timings
        ls -l target/release/deps | grep -v '\.\(d\|rmeta\|rlib\|so\)$' >$timing/binaries

        # The same test programs again, with the cheap restic and with the real one.
        (PATH=${restic-cheap}/bin:$PATH; command -v restic; tests cheap-1)
        tests real-2
        (PATH=${restic-cheap}/bin:$PATH; tests cheap-2)

        # What the package compiles, first and alone, then what is left for the tests.
        rm -rf target
        inheritCargoArtifacts
        mark "package-first start"
        cargo build --release --locked --timings
        mark "package-first package-done"
        cp target/cargo-timings/cargo-timing.html $timing/compile-package.html || ls -R target/cargo-timings
        cargo nextest run --cargo-profile release --no-run --timings
        mark "package-first end"
        cp target/cargo-timings/cargo-timing.html $timing/compile-after-package.html || ls -R target/cargo-timings
      '';
    }
  );
}

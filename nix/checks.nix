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
        keep() { cp target/cargo-timings/cargo-timing.html $timing/compile-$1.html || ls -R target; }
        tests() {
          local name=$1
          shift
          mark "$name start"
          cargo nextest run --cargo-profile release --no-fail-fast \
            --tool-config-file timing:${junit} "$@" || echo "$name FAILED"
          mark "$name end"
          cp target/nextest/default/junit.xml $timing/junit-$name.xml
        }
        # Compiles the test programs from the state the check starts from: the dependencies alone.
        compile() {
          local name=$1
          shift
          rm -rf target
          inheritCargoArtifacts
          mark "$name start"
          cargo nextest run --cargo-profile release --no-run --timings "$@" || echo "$name FAILED"
          mark "$name end"
          keep $name
        }
        cheap=${restic-cheap}/bin
        mark "check start"
      '';
      # Everything below comes after the real check has ended.
      postCheck = ''
        mark "check end"
        cp target/nextest/default/junit.xml $timing/junit-check.xml
        keep check

        # The same test programs again, with the cheap restic.
        (PATH=$cheap:$PATH; tests cheap-1)

        # Six tests at a time instead of four: some of them mostly wait.
        tests six-real --test-threads 6
        (PATH=$cheap:$PATH; tests six-cheap --test-threads 6)

        # Our own crates less optimised, on the same optimised dependencies.
        for level in 0 1; do
          own=()
          for crate in ai-tools ai-core ai-server app-core; do
            own+=(--config "profile.release.package.$crate.opt-level=$level")
          done
          compile opt$level-compile "''${own[@]}"
          tests opt$level-real "''${own[@]}"
          (PATH=$cheap:$PATH; tests opt$level-cheap "''${own[@]}")
        done

        # The files of tests/ as one program instead of 22. Compiled only: the names of the
        # snapshots change with the module's path.
        cp Cargo.toml ../Cargo.toml.kept
        for t in tests/*.rs; do
          echo "#[path = \"$(basename $t)\"] mod $(basename $t .rs);"
        done >../all.rs
        mv ../all.rs tests/all.rs
        sed -i '0,/^\[package\]$/s//[package]\nautotests = false/' Cargo.toml
        printf '\n[[test]]\nname = "all"\npath = "tests/all.rs"\n' >>Cargo.toml
        compile one-program
        mv ../Cargo.toml.kept Cargo.toml
        rm tests/all.rs

        # What the package compiles, first and alone, then what is left for the tests.
        rm -rf target
        inheritCargoArtifacts
        mark "package-first start"
        cargo build --release --locked --timings
        mark "package-first package-done"
        keep package
        cargo nextest run --cargo-profile release --no-run --timings
        mark "package-first end"
        keep after-package
      '';
    }
  );
}

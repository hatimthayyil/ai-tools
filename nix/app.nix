# The desktop app's Cargo workspace (app/), built and checked apart from the CLI. Only these
# derivations take libghostty-vt, and through it Zig at build time.
{ pkgs, craneLib }:
let
  inherit (pkgs) lib;
  libghostty-vt = pkgs.callPackage ./libghostty-vt.nix { };
  src = lib.fileset.toSource {
    root = ../app;
    fileset = lib.fileset.unions [
      ../app/Cargo.toml
      ../app/Cargo.lock
      ../app/terminal-core
    ];
  };
  common = {
    inherit src;
    pname = "ai-tools-app";
    version = "0.0.0";
    strictDeps = true;
    # The binding is a git dependency; crane fetches it at the revision Cargo.lock names.
    cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };
    # libghostty-vt-sys finds the library through pkg-config. Its build script never runs Zig.
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = [ libghostty-vt.dev ];
  };
  cargoArtifacts = craneLib.buildDepsOnly common;
in
if !lib.meta.availableOn pkgs.stdenv.hostPlatform libghostty-vt then
  {
    packages = { };
    checks = { };
  }
else
  {
    packages = {
      inherit libghostty-vt;
      # The workspace, built. It holds only libraries so far, so it installs nothing.
      app = craneLib.buildPackage (
        common
        // {
          inherit cargoArtifacts;
          doCheck = false;
          doNotPostBuildInstallCargoBinaries = true;
          installPhaseCommand = "mkdir -p $out";
        }
      );
    };
    checks = {
      # cargo test: unit, integration and doc tests. The build script fails the build, with both
      # versions named, when libghostty-vt and the binding disagree.
      app-tests = craneLib.cargoTest (common // { inherit cargoArtifacts; });
      app-clippy = craneLib.cargoClippy (
        common
        // {
          inherit cargoArtifacts;
          cargoClippyExtraArgs = "--all-targets -- --deny warnings";
        }
      );
      app-fmt = craneLib.cargoFmt common;
    };
  }

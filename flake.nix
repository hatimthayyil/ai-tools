{
  inputs = {
    crane.url = "github:ipetkov/crane";
    # dev pins nixpkgs and rust-overlay, also for the development shell.
    dev.url = "github:hatimthayyil/dev";
    nixpkgs.follows = "dev/nixpkgs";
    rust-overlay.follows = "dev/rust-overlay";
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      dev,
      rust-overlay,
    }:
    let
      inherit (nixpkgs) lib;
      perSystem = lib.genAttrs [ "x86_64-linux" "aarch64-darwin" ] (
        system:
        let
          # Nothing unfree but the adapter for Claude Code, which contains Anthropic's Claude Agent SDK.
          pkgs = import nixpkgs {
            inherit system;
            config.allowUnfreePredicate = package: lib.getName package == "claude-agent-acp";
          };
          # The shell's compiler: dev/envs/rust takes the same channel.
          craneLib = (crane.mkLib pkgs).overrideToolchain (
            pkgs:
            (rust-overlay.lib.mkRustBin { } pkgs.buildPackages).stable.latest.minimal.override {
              extensions = [
                "clippy"
                "rustfmt"
              ];
            }
          );
          inherit (import ./nix/build.nix { inherit lib craneLib; })
            common
            cargoArtifacts
            ;
          ai = import ./nix/package.nix {
            inherit
              self
              lib
              pkgs
              craneLib
              common
              cargoArtifacts
              ;
          };
        in
        {
          packages = {
            inherit ai;
            default = ai;
          };
          checks = import ./nix/checks.nix {
            inherit
              pkgs
              craneLib
              common
              cargoArtifacts
              ;
            inherit (dev.packages.${system}) quint;
          };
        }
      );
    in
    {
      packages = lib.mapAttrs (_: outputs: outputs.packages) perSystem;
      checks = lib.mapAttrs (_: outputs: outputs.checks) perSystem;
      homeModules.default = import ./nix/home.nix self;
    };
}

{
  description = "ai: memory, threads and transcript backup for AI coding agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    dev.url = "github:hatimthayyil/dev";
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      dev,
    }:
    let
      inherit (nixpkgs) lib;
      forAllSystems = lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      perSystem =
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          craneLib = crane.mkLib pkgs;
          inherit (import ./nix/build.nix { inherit lib pkgs craneLib; })
            src
            common
            version
            cargoArtifacts
            ;
          ai = import ./nix/package.nix {
            inherit
              self
              lib
              pkgs
              craneLib
              common
              version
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
              dev
              system
              src
              common
              version
              cargoArtifacts
              ;
          };
        };
    in
    {
      packages = forAllSystems (system: (perSystem system).packages);

      checks = forAllSystems (system: (perSystem system).checks);

      homeModules.default = import ./nix/home.nix self;
    };
}

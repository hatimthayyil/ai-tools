{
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
      perSystem = lib.genAttrs [ "x86_64-linux" "aarch64-darwin" ] (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          craneLib = crane.mkLib pkgs;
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
          devShells.ci = import ./nix/ci-shell.nix {
            inherit pkgs;
            inherit (dev.packages.${system}) quint;
          };
        }
      );
    in
    {
      packages = lib.mapAttrs (_: outputs: outputs.packages) perSystem;
      checks = lib.mapAttrs (_: outputs: outputs.checks) perSystem;
      devShells = lib.mapAttrs (_: outputs: outputs.devShells) perSystem;
      homeModules.default = import ./nix/home.nix self;
    };
}

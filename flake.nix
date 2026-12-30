{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    dev.url = "github:hatimthayyil/dev";
    # Its Nix files alone: its flake brings nine inputs that a build does not use.
    crate2nix = {
      url = "github:nix-community/crate2nix/416d230c";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      dev,
      crate2nix,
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
          inherit (dev.packages.${system}) quint;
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
              quint
              ;
          };
          # The same package and checks, one derivation for each crate.
          perCrate = import ./nix/crate2nix.nix {
            inherit
              lib
              pkgs
              crate2nix
              quint
              ai
              ;
          };
        }
      );
    in
    {
      packages = lib.mapAttrs (_: outputs: outputs.packages) perSystem;
      checks = lib.mapAttrs (_: outputs: outputs.checks) perSystem;
      legacyPackages = lib.mapAttrs (_: outputs: { inherit (outputs) perCrate; }) perSystem;
      homeModules.default = import ./nix/home.nix self;
    };
}

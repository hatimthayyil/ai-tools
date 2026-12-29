# What CI's cargo job runs with: the versions that the package and its checks are built with.
{ pkgs, quint }:
pkgs.mkShell {
  packages = [
    pkgs.cargo
    pkgs.rustc
    pkgs.clippy
    pkgs.rustfmt
    pkgs.cargo-nextest
    pkgs.cargo-machete
    # The tests run these. cacert: the API backend's HTTP client loads the CA certificates.
    pkgs.git
    pkgs.restic
    pkgs.cacert
    quint
  ];
}

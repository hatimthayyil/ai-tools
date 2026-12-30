# Our settings for kache, the compiler cache for the dependencies: a crate, C file or build script
# compiled in one checkout is not compiled again in the next. Our own packages are always compiled.
# kache itself comes from dev/envs/kache (devenv.yaml). Where the cache is and how large it may grow
# is each machine's choice, in /etc/kache/config.toml. kache does not read ~/.config/kache/config.toml
# here, because KACHE_CONFIG names this file instead.
{ pkgs, ... }:
let
  # kache ignores a key it does not know: when dev brings a newer kache, check that these exist.
  settings = (pkgs.formats.toml { }).generate "kache.toml" {
    cache = {
      local_only = true;
      # Our own packages never enter the cache: cargo sets the variable for the packages it was
      # asked to build, and compiles only our own code incrementally.
      bypass_env = [ "CARGO_PRIMARY_PACKAGE" ];
      bypass_argv = [ "incremental=" ];
      preserve_incremental = true;
      # Nothing is copied from another checkout's build folder.
      seed_new_targets = false;
      seed_incremental = false;
      adaptive_incremental = false;
    };
  };
in
{
  env.KACHE_CONFIG = "${settings}";
}

# kache, a compiler cache for the dependencies: a crate, C file or build script compiled in one
# checkout is not compiled again in the next. Our own packages are always compiled. Where the cache
# and the build folder are is each machine's choice, in devenv.local.nix.
{
  pkgs,
  lib,
  config,
  ...
}:
let
  # The release's binary: nixpkgs has an older version without fixes we need, and kache's own flake
  # would compile it here. An update changes `version` and `hash`, and checks that the settings
  # below still exist, since kache ignores a key it does not know.
  kache = pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
    pname = "kache-bin";
    version = "2.6.0";
    src = pkgs.fetchurl {
      url = "https://github.com/kunobi-ninja/kache/releases/download/v${finalAttrs.version}/kache-x86_64-unknown-linux-musl.tar.gz";
      hash = "sha256-h3fx7YTwSllR4dVWWZ5atfvSXOf1R+MkqTkrfILblY8=";
    };
    sourceRoot = ".";
    dontBuild = true;
    dontStrip = true;
    dontPatchELF = true;
    installPhase = "install -Dm755 -t $out/bin kache kache-engine";
  });

  settings = (pkgs.formats.toml { }).generate "kache.toml" {
    cache = {
      local_only = true;
      local_max_size = "20GiB";
      # Our own packages never enter the cache: cargo sets the variable for the packages it was
      # asked to build, and compiles only our own code incrementally.
      bypass_env = [ "CARGO_PRIMARY_PACKAGE" ];
      bypass_argv = [ "incremental=" ];
      preserve_incremental = true;
      # Nothing is copied from another checkout's build folder, and no build folder is cleaned.
      seed_new_targets = false;
      seed_incremental = false;
      adaptive_incremental = false;
      auto_clean_orphaned_targets = false;
      auto_clean_unused_units_days = 0;
      auto_clean_outdated_units = false;
      auto_share_target_files = false;
    };
  };

  salt = toString config.languages.rust.toolchainPackage;
in
# The binary is for this system only. On others the shell has no wrapper and builds are not cached.
lib.mkIf (pkgs.stdenv.hostPlatform.system == "x86_64-linux") {
  packages = [ kache ];

  env = {
    RUSTC_WRAPPER = "${kache}/bin/kache";
    KACHE_CONFIG = "${settings}";
    KACHE_KEY_SALT = salt;
    # devenv gives each checkout its own library path and random seed in the linker's and the C
    # compiler's flags. kache keys on the linker's, so another checkout would find little in the cache.
    NIX_NO_SELF_RPATH = "1";
    NIX_OUTPATH_USED_AS_RANDOM_SEED = "/nix/store/aitoolsdev";
  };

  # kache leaves the C compiler's flags out of its keys for C code and build scripts, so a changed
  # header folder would return an old object. In the salt, a change of these flags refills the cache.
  #
  # With a config file it cannot read, kache falls back to its defaults without a word, and those
  # cache our own packages. The check fails when the file is missing, is not TOML, or lacks the rule.
  enterShell = ''
    export KACHE_KEY_SALT="${salt} $NIX_CFLAGS_COMPILE"
    if ! ${kache}/bin/kache config get cache.bypass_env >/dev/null; then
      echo "kache cannot use its config file, $KACHE_CONFIG: builds in this shell are not cached." >&2
      unset RUSTC_WRAPPER
    fi
  '';
}

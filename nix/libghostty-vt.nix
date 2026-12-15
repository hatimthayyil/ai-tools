# libghostty-vt, the terminal emulator core of the desktop app, built from the release's two
# tarballs as Ghostty's PACKAGING-LIBGHOSTTY.md describes. The deps tarball holds exactly the Zig
# packages the library needs, unpacked in the layout `zig build --system` reads, so the build needs
# no network. An update changes `version` and the two hashes (`nix store prefetch-file --unpack`),
# `zig_0_17` when a release moves to a new Zig minor, and the binding's rev in app/Cargo.toml to one
# generated from the same headers. The app's build fails if the two versions do not agree.
{
  lib,
  stdenv,
  fetchzip,
  removeReferencesTo,
  zig_0_17,
  optimize ? "ReleaseFast",
}:
stdenv.mkDerivation (finalAttrs: {
  pname = "libghostty-vt";
  version = "1.1.0";

  src = fetchzip {
    url = "https://release.files.ghostty.org/libghostty-vt/${finalAttrs.version}/libghostty-vt-${finalAttrs.version}.tar.gz";
    hash = "sha256-gPmpCn3p+TerGwXPDBaaISF7LvYbFeAAaZuIkU66eAQ=";
  };
  zigDeps = fetchzip {
    url = "https://release.files.ghostty.org/libghostty-vt/${finalAttrs.version}/libghostty-vt-${finalAttrs.version}-deps.tar.gz";
    hash = "sha256-bqi6TjqxfMtLYyStfHeqZBPsapfdJHVT3ILxL7u+kEQ=";
  };

  # zig's setup hook supplies the configure, build and install phases, passes -j$NIX_BUILD_CORES,
  # and points ZIG_GLOBAL_CACHE_DIR at a new, empty directory, as --system requires.
  nativeBuildInputs = [
    zig_0_17
    removeReferencesTo
  ];
  dontSetZigDefaultFlags = true;
  zigBuildFlags = [
    "--system"
    "${finalAttrs.zigDeps}"
    "-Doptimize=${optimize}"
    "-Dcpu=baseline"
    # libghostty-vt keeps its debug info unless asked, for packagers who split it out. Without it
    # the archive is 6 MB instead of 23 MB.
    "-Dstrip=true"
  ];

  # The Rust binding links the static archive. It, the headers and the pkg-config files go in dev,
  # so a program's runtime closure holds none of them.
  outputs = [
    "out"
    "dev"
  ];
  postInstall = ''
    mkdir -p "$dev/lib"
    mv "$out/lib/libghostty-vt.a" "$dev/lib/"
  '';
  postFixup = ''
    substituteInPlace "$dev/lib/pkgconfig/libghostty-vt-static.pc" --replace-fail "$out" "$dev"
    # A few C and C++ objects still name the Zig headers, the sources and glibc's headers. Those
    # references would put Zig and its LLVM (0.5-1.9 GiB) in the closure of dev, and so of every
    # development shell.
    remove-references-to -t ${zig_0_17} -t ${finalAttrs.zigDeps} -t ${lib.getDev stdenv.cc.libc} \
      "$dev/lib/libghostty-vt.a"
  '';
  disallowedRequisites = [ zig_0_17 ];

  meta = {
    description = "Ghostty's terminal emulation library";
    homepage = "https://ghostty.org";
    license = lib.licenses.mit;
    # Darwin would need cctools, fixDarwinDylibNames and xcbuild, as Ghostty's own expression adds.
    platforms = lib.platforms.linux;
    pkgConfigModules = [
      "libghostty-vt"
      "libghostty-vt-static"
    ];
  };
})

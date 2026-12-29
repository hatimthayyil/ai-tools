# LikeC4, which draws the architecture in spec/architecture. nixpkgs does not have it, and its
# release is an npm package without a lock file.
#
# npm picks the versions of the dependencies as the registry stood on the day `before`, and
# `outputHash` holds the result: a build that fetches anything else fails. An update changes
# `version`, `before` and `outputHash`.
{
  lib,
  stdenvNoCC,
  nodejs,
  cacert,
  makeWrapper,
}:
stdenvNoCC.mkDerivation (finalAttrs: {
  pname = "likec4";
  version = "1.62.0";

  src = stdenvNoCC.mkDerivation {
    name = "likec4-node-modules-${finalAttrs.version}";
    before = "2026-12-17";
    nativeBuildInputs = [
      nodejs
      cacert
    ];
    dontUnpack = true;
    dontFixup = true;
    # No install script runs, so Playwright downloads no browser. Vite, which serves the page, would
    # keep its cache beside the package, where nothing can be written: it is given another folder.
    buildPhase = ''
      export HOME=$TMPDIR
      echo '{}' > package.json
      npm install --before="$before" --ignore-scripts --no-audit --no-fund --no-update-notifier \
        likec4@${finalAttrs.version}
      rm node_modules/.package-lock.json
      substituteInPlace node_modules/vite/dist/node/chunks/node.js \
        --replace-fail 'if (config.cacheDir) cacheDir =' \
          'if (config.cacheDir ??= process.env.LIKEC4_CACHE_DIR) cacheDir ='
    '';
    # Node looks for packages in a folder of this name.
    installPhase = "install -d $out && mv node_modules $out";
    outputHashMode = "recursive";
    outputHash = "sha256-PZBZAxBceDlNVWgHBXgXkizDY661UaFy7j81BwNHiVc=";
  };

  nativeBuildInputs = [ makeWrapper ];
  dontUnpack = true;
  # With CI set, LikeC4 does not ask the npm registry for a newer version.
  installPhase = ''
    makeWrapper ${lib.getExe nodejs} $out/bin/likec4 \
      --add-flags $src/node_modules/likec4/bin/likec4.mjs \
      --set-default CI 1 \
      --run 'export LIKEC4_CACHE_DIR="''${LIKEC4_CACHE_DIR:-''${XDG_CACHE_HOME:-$HOME/.cache}/likec4}"'
  '';

  meta = {
    description = "Architecture diagrams from text";
    homepage = "https://likec4.dev";
    license = lib.licenses.mit;
    mainProgram = "likec4";
    platforms = [ "x86_64-linux" ];
  };
})

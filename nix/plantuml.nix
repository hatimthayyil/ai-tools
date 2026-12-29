# PlantUML's released jar. nixpkgs' own package is not in the binary cache at our pin, so every
# machine would compile it and run its tests. An update changes `version` and `hash`.
{
  lib,
  stdenvNoCC,
  fetchurl,
  jre,
  graphviz,
  makeBinaryWrapper,
}:
stdenvNoCC.mkDerivation (finalAttrs: {
  pname = "plantuml";
  version = "1.2026.10";

  src = fetchurl {
    url = "https://github.com/plantuml/plantuml/releases/download/v${finalAttrs.version}/plantuml-${finalAttrs.version}.jar";
    hash = "sha256-6byeay63FejAySnz3LX8GSO+E/N1mbCcKTxm01TohoY=";
  };

  nativeBuildInputs = [ makeBinaryWrapper ];
  dontUnpack = true;
  installPhase = ''
    install -Dm644 $src $out/lib/plantuml.jar
    makeWrapper ${lib.getExe jre} $out/bin/plantuml \
      --argv0 plantuml \
      --set GRAPHVIZ_DOT ${lib.getExe' graphviz "dot"} \
      --add-flags "-jar $out/lib/plantuml.jar"
  '';

  meta = {
    description = "Draw UML diagrams from text";
    homepage = "https://plantuml.com";
    license = lib.licenses.gpl3Plus;
    sourceProvenance = [ lib.sourceTypes.binaryBytecode ];
    mainProgram = "plantuml";
  };
})

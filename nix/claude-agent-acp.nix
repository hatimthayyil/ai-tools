# nixpkgs' claude-agent-acp without Claude Code, of which it holds two: nixpkgs' own package, and the
# program that the Claude Agent SDK brings from npm. `ai` names the user's in CLAUDE_CODE_EXECUTABLE.
#
# An update changes `version` and the two hashes, here, whatever version nixpkgs has: `src`'s is that
# of the source, and `npmDeps`' that of the dependencies in the lock file as `postPatch` leaves it.
{
  lib,
  claude-agent-acp,
  fetchFromGitHub,
  fetchNpmDeps,
  jq,
}:
claude-agent-acp.overrideAttrs (
  finalAttrs: prevAttrs: {
    version = "0.120.1";
    src = fetchFromGitHub {
      owner = "agentclientprotocol";
      repo = "claude-agent-acp";
      tag = "v${finalAttrs.version}";
      hash = "sha256-bTn1X6EelsB0ahQvMRpEBihzNZMAx/fP5Jq8osn2a8I=";
    };
    # Takes the SDK's Claude Code for each platform, more than 1 GB in all, out of the lock file, and
    # nothing else that the SDK may come to depend on. A list that this empties goes too.
    postPatch = ''
      ${lib.getExe jq} '
        def is_program: test("@anthropic-ai/claude-agent-sdk-(darwin|linux|win32)-[^/]+$");
        .packages |= with_entries(
          select(.key | is_program | not)
          | if .value.optionalDependencies then
              .value.optionalDependencies |= with_entries(select(.key | is_program | not))
              | if .value.optionalDependencies == {} then del(.value.optionalDependencies) end
            end
        )
      ' package-lock.json >package-lock.json.new
      mv package-lock.json.new package-lock.json
    '';
    npmDeps = fetchNpmDeps {
      name = "${finalAttrs.pname}-${finalAttrs.version}-npm-deps";
      inherit (finalAttrs) src postPatch;
      hash = "sha256-BOCz9WxDbic7KpW+BZuvAwQPLtAUvr0orCHFg2yI/lU=";
    };
    # In place of the wrapper that names nixpkgs' Claude Code.
    postInstall = ''
      copies=$(find $out \( \
        -name claude \
        -o -path '*/node_modules/@anthropic-ai/claude-agent-sdk-*' \
        -o -path '*/node_modules/@anthropic-ai/claude-code*' \
      \) -prune)
      if [[ -n $copies ]]; then
        echo "The package holds a Claude Code of its own: $copies" >&2
        exit 1
      fi
    '';
    doInstallCheck = true;
    installCheckPhase = ''
      runHook preInstallCheck
      printed=$($out/bin/claude-agent-acp --version)
      if [[ $printed != ${finalAttrs.version} ]]; then
        echo "claude-agent-acp --version prints: $printed" >&2
        exit 1
      fi
      runHook postInstallCheck
    '';
    meta = prevAttrs.meta // {
      # Of the adapter, and of the Claude Agent SDK in it. nixpkgs names the adapter's alone.
      license = [
        lib.licenses.asl20
        lib.licenses.unfree
      ];
    };
  }
)

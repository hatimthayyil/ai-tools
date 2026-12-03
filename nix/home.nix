# Home Manager module: installs `ai` with its shell completions and man pages
# (programs.ai-tools), and backs up every harness's transcripts with `ai backup`
# (services.ai-tools.backup). Both use programs.ai-tools.package.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.ai-tools;
in
{
  options.programs.ai-tools = {
    enable = lib.mkEnableOption "ai, with its shell completions and man pages";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.ai;
      defaultText = lib.literalExpression "ai-tools.packages.\${system}.ai";
      description = "The ai that programs.ai-tools installs and ai-tools' services run.";
    };
  };

  options.services.ai-tools = {
    backup.enable = lib.mkEnableOption "backing up every harness's transcripts with restic, again and again, as [backup] in ~/.ai/ai.toml sets it";
  };

  config = lib.mkMerge [
    (lib.mkIf cfg.enable {
      home.packages = [ cfg.package ];
    })

    (lib.mkIf config.services.ai-tools.backup.enable {
      # Outside every sandbox. Started with the user manager, so it runs from boot when the user
      # lingers, else from the first login. It reads [backup] before each run, so a change to
      # the settings needs no restart.
      systemd.user.services.ai-tools-backup = {
        Unit.Description = "Back up every harness's transcripts with restic";
        Service = {
          ExecStart = "${lib.getExe cfg.package} backup watch";
          # A run cut short loses nothing; the next one backs up what it left. Broken settings
          # end the service, which then tries again.
          Restart = "on-failure";
          RestartSec = "30s";
          Nice = 10;
        };
        Install.WantedBy = [ "default.target" ];
      };
    })
  ];
}

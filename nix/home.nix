# Home Manager module: installs `ai` with its shell completions and man pages
# (programs.ai-tools), backs up every harness's transcripts with `ai backup`
# (services.ai-tools.backup), and runs `ai server` (services.ai-tools.server). All use
# programs.ai-tools.package.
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
    # Commands ask the server for the memory, so it runs wherever ai is installed.
    server.enable = lib.mkEnableOption "the server of ai for ~/.ai, from login on" // {
      default = cfg.enable;
      defaultText = lib.literalExpression "config.programs.ai-tools.enable";
    };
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

    (lib.mkIf config.services.ai-tools.server.enable {
      # The units that `ai server install` writes, which crates/ai-server/src/service.rs explains.
      # Home Manager makes these links, and `ai` leaves a service that is a link alone.
      systemd.user.sockets.ai-tools-server = {
        Unit.Description = "The socket of ai's server";
        Socket = {
          ListenStream = "%h/.ai/server.sock";
          SocketMode = "0600";
        };
        Install.WantedBy = [ "sockets.target" ];
      };
      systemd.user.services.ai-tools-server = {
        Unit = {
          Description = "ai's server";
          Requires = [ "ai-tools-server.socket" ];
          After = [ "ai-tools-server.socket" ];
        };
        Service = {
          ExecStart = "${lib.getExe cfg.package} server run";
          KillMode = "mixed";
          UnsetEnvironment = "AI_HOME";
          Restart = "on-failure";
        };
        Install.WantedBy = [ "default.target" ];
      };
    })
  ];
}

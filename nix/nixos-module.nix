# NixOS module: installs line4linux and enables the daemon socket for every user, so the first
# `line-gui` starts the daemon (docs/src/prepare/linux-platform.md §5, §9.4). The service's own
# `WantedBy=graphical-session.target` is left to the 「ログイン時に起動」 setting, which the daemon
# applies with `systemctl --user enable/disable`; a link under /etc could not be turned off there.
self:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.line4linux;
in
{
  options.programs.line4linux = {
    enable = lib.mkEnableOption "line4linux, an unofficial LINE client";
    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "line4linux.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The line4linux package.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];
    systemd.packages = [ cfg.package ];
    systemd.user.sockets."io.github.haruki_nikaidou.Line4Linux.Daemon".wantedBy = [ "sockets.target" ];
  };
}

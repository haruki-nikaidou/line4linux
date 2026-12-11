# Home-Manager module: installs line4linux and enables the daemon socket, so the first
# `line-gui` starts the daemon (docs/src/prepare/linux-platform.md §5, §9.4). The service's own
# `WantedBy=graphical-session.target` is left to the 「ログイン時に起動」 setting, which the daemon
# applies with `systemctl --user enable/disable`.
self:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.line4linux;
  socket = "io.github.haruki_nikaidou.Line4Linux.Daemon.socket";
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
    home.packages = [ cfg.package ];
    systemd.user.packages = [ cfg.package ];
    # What `systemctl --user enable` does for the socket's `WantedBy=sockets.target`.
    xdg.configFile."systemd/user/sockets.target.wants/${socket}".source =
      "${cfg.package}/share/systemd/user/${socket}";
  };
}

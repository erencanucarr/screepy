self:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.screepy;
  toml = pkgs.formats.toml { };
  inherit (lib) mkOption types;

  opt =
    type: description:
    mkOption {
      type = types.nullOr type;
      default = null;
      inherit description;
    };

  prune =
    value:
    if builtins.isAttrs value then
      lib.filterAttrs (_: v: v != null && v != { }) (lib.mapAttrs (_: prune) value)
    else
      value;

  settings = prune cfg.settings;
  languages = cfg.settings.ocr.languages or null;
  package =
    if languages == null then cfg.package else cfg.package.override { ocrLanguages = languages; };
in
{
  options.programs.screepy = {
    enable = lib.mkEnableOption "screepy, a screenshot, recording, OCR and QR tool for Hyprland, Sway and other layer-shell Wayland compositors";

    package = mkOption {
      type = types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "screepy.packages.\${system}.default";
      description = "The screepy package. It must accept an `ocrLanguages` override when `settings.ocr.languages` is set.";
    };

    systemd.enable = mkOption {
      type = types.bool;
      default = true;
      description = "Whether to run `screepy daemon` as a systemd user service bound to `graphical-session.target`. Without it the daemon starts on the first command.";
    };

    settings = mkOption {
      default = { };
      example = lib.literalExpression ''
        {
          appearance = "dark";
          ocr.languages = [ "eng" "tur" ];
          video.fps = 30;
          theme = {
            accent = "#5FB3C8";
            light.accent = "#2B8AA3";
          };
        }
      '';
      description = ''
        Written to {file}`$XDG_CONFIG_HOME/screepy/config.toml`. Unset options keep the
        built-in defaults; see `man screepy` for every key.
      '';
      type = types.submodule {
        freeformType = toml.type;

        options = {
          appearance = opt (types.enum [
            "auto"
            "light"
            "dark"
          ]) "Colour scheme of the interface; `auto` follows the desktop (default `auto`).";

          folders = {
            pictures = opt types.str "Folder for screenshots: an absolute or `~/` path, or a name inside the XDG pictures directory (default `Screenshots`, localised).";
            videos = opt types.str "Folder for recordings and GIFs: an absolute or `~/` path, or a name inside the XDG videos directory (default `Screen Recordings`, localised).";
          };

          video = {
            enable = opt types.bool "Whether the video kind is offered (default true).";
            fps = opt (types.ints.between 1 240) "Frame rate of video recordings (default 60).";
            quality = opt (types.ints.between 0 51) "x264 CRF; lower means higher quality and larger files (default 20).";
          };

          gif = {
            enable = opt types.bool "Whether the GIF kind is offered (default true).";
            fps = opt (types.ints.between 1 50) "Frame rate of GIF recordings (default 15).";
            maxWidth = opt (types.ints.between 16 7680) "Maximum GIF width in pixels (default 960).";
          };

          scroll = {
            interval = opt (types.ints.between 30 2000) "Milliseconds between frames grabbed during a scrolling capture (default 150).";
            maxHeight = opt (types.ints.between 500 200000) "Height in pixels at which a scrolling capture stops growing (default 30000).";
          };

          ocr = {
            enable = opt types.bool "Whether the text kind is offered (default true).";
            languages = opt (types.listOf types.str) "Tesseract language codes; only these models are installed (default `[ \"eng\" ]`).";
          };

          qr.enable = opt types.bool "Whether the QR kind is offered (default true).";

          theme = mkOption {
            type = toml.type;
            default = { };
            example = {
              accent = "#5FB3C8";
              radius = 4;
              dark.bar = "#F2151C25";
            };
            description = "Theme overrides: colour tokens, metrics, `family`, `mono`, `inks`, `strokes`, and `light` / `dark` tables for one appearance.";
          };
        };
      };
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ package ];

    xdg.configFile."screepy/config.toml" = lib.mkIf (settings != { }) {
      source = toml.generate "screepy-config.toml" settings;
    };

    systemd.user.services.screepy = lib.mkIf cfg.systemd.enable {
      Unit = {
        Description = "screepy screenshot daemon";
        Documentation = [ "man:screepy(1)" ];
        PartOf = [ "graphical-session.target" ];
        After = [ "graphical-session.target" ];
        ConditionEnvironment = "WAYLAND_DISPLAY";
      };
      Service = {
        ExecStart = "${lib.getExe package} daemon";
        Restart = "on-failure";
        RestartSec = 2;
      };
      Install.WantedBy = [ "graphical-session.target" ];
    };
  };
}

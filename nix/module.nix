{ config, lib, pkgs, ... }:

let
  cfg = config.services.ironland-compositor;
  settingsFormat = pkgs.formats.toml { };
in
{
  imports = [
    (lib.mkRemovedOptionModule [ "services" "ironland-compositor" "vm" "extraPackages" ] ''
      A VM now runs exactly one program, installed in its own image: list the
      packages per program in `services.ironland-compositor.vm.programs.<entry id>.packages`.
    '')
  ];

  options.services.ironland-compositor.vm = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Launching programs in QEMU VMs (the launcher's VM tabs, reached with
        the Left/Right arrow keys). Builds one guest disk image per entry of
        `programs` (`nix/vm-guest.nix`) with the system and links it at
        `/etc/ironland-compositor/vm/<entry id>.qcow2`, where the compositor
        finds it whenever `[vm.programs]` doesn't name another. The guest
        accepts the login key(s) the compositor hands it at boot:
        `[vm] public_key`/`public_key_file`, else `~/.ssh/id_ed25519.pub`
        plus whatever the ssh-agent holds, and ssh uses the agent (or
        `~/.ssh/id_*`) to log in. On by default; set to false to skip
        building the guest images.
      '';
    };
    user = lib.mkOption {
      type = lib.types.str;
      default = "user";
      description = "Account inside the guest the compositor logs in as.";
    };
    programs = lib.mkOption {
      default = { };
      type = lib.types.attrsOf (lib.types.submodule {
        options.packages = lib.mkOption {
          type = lib.types.listOf lib.types.package;
          example = lib.literalExpression "[ pkgs.alacritty ]";
          description = ''
            What is installed in this program's VM: the program itself, under
            the command name its desktop entry's `Exec=` uses, and anything it
            needs. Nothing else is in the image (besides `waypipe` and an SSH
            server), so each VM starts with just its one program.
          '';
        };
      });
      example = lib.literalExpression ''
        {
          Alacritty.packages = [ pkgs.alacritty ];
          "org.gnome.Calculator".packages = [ pkgs.gnome-calculator ];
        }
      '';
      description = ''
        The programs that can be started in a VM, by desktop entry id (the
        `.desktop` file name without the suffix, matching what the launcher
        lists: `Alacritty` for `Alacritty.desktop`). Each gets its own guest
        image with exactly the given packages installed, started from the
        launcher's VM tabs. Only the programs named here appear under those
        tabs, and a program's desktop entry still has to be installed on the
        host, since the launcher reads it from there.
      '';
    };
    images = lib.mkOption {
      type = lib.types.attrsOf lib.types.path;
      readOnly = true;
      description = "The built guest disk images (qcow2), by program.";
    };
  };

  options.services.ironland-compositor.settings = lib.mkOption {
    type = settingsFormat.type;
    default = { };
    description = ''
      Settings for ironland-compositor, written to
      `/etc/ironland-compositor/config.toml` and read by the compositor at
      startup (a restart is needed to pick up changes). See the
      compositor's `src/config.rs` for the full schema: keyboard layout
      under `keyboard` (passed straight through to xkbcommon), the
      terminal launched by the `run_terminal` shortcut under `terminal`, the
      browser/file manager launched by `open_browser`/`open_file_manager`
      under `browser`/`file_manager`,
      `top_bar` (whether windows may get a compositor-drawn header/title
      bar for server-side decoration; off by default, so windows that leave
      their decoration to the compositor have none), key bindings under
      `shortcuts` —
      only the actions you set there override the built-in defaults, so a
      partial table is fine — and
      per-monitor settings under `outputs.<connector-name>` (e.g.
      `outputs."eDP-1"`, `outputs."HDMI-A-1"`): `primary` marks the main
      monitor, `refresh_rate` selects its refresh rate in millihertz,
      `rotation` turns its picture clockwise by 90, 180 or 270 degrees,
      `detached_workspaces` (default false) leaves it out of the shared
      switching of `workspaces.mode = "combined"`, so it stays put when the
      other monitors switch and is switched on its own,
      `mirror_of` duplicates another output's position onto this one, and
      `position` places this output relative to another
      (`right_of`/`left_of`/`above`/`below`, each an output name) or at an
      absolute `{ x, y }`. An output not listed here is auto-placed to the
      right of the others, matching the compositor's previous behavior.
      Pen and touch devices are under `input_devices."<name>"`, named as
      `ironlandctl tablets detect` prints them: `output` is the output the
      device points at (by default the one of the same physical size), and
      `rotation` turns its input on top of that output's rotation.
      Gaussian background blur for translucent application windows is under
      `blur`, with `enabled` (default false) and `radius` (default 12). The
      mouse cursor theme is under `cursor`: `theme` (an installed Xcursor
      theme name) and `size` (in pixels); leaving either unset falls back to
      the `XCURSOR_THEME`/`XCURSOR_SIZE` environment variables, or the
      compositor's own built-in cursor if those aren't set either.
      `return_after_pen` there (default false) puts the cursor back where it
      was before a pen was used, once the pen leaves the tablet's range. And
      virtual desktops under `workspaces`: `mode` is `"per_monitor"`
      (default, each output has its own set) or `"combined"` (every output
      switches together, except the ones with `detached_workspaces`); `count` is the starting number of workspaces
      (default 4); `dynamic` (default false), if true, grows the count on
      demand and prunes empty trailing workspaces automatically instead of
      keeping it fixed at `count`; `overlay` (default true) shows a row of
      dots on screen briefly whenever the active workspace changes;
      `keep_disconnected` (default true) parks a disconnected monitor's
      workspaces and windows (even if it was the last monitor) and restores
      them when a monitor returns on the same connector, instead of moving
      its windows onto another monitor. Switch
      workspaces with Super+Left/Right; move the focused window to an
      adjacent one and follow it there with Super+Alt+Left/Right, or move it
      without following with Super+Ctrl+Alt+Left/Right (all rebindable in
      `shortcuts` as `workspace_left`/`workspace_right`,
      `move_workspace_left_follow`/`move_workspace_right_follow`, and
      `move_workspace_left`/`move_workspace_right`). Super+L locks the screen
      until the user's password is entered again (PAM; rebindable as
      `lock_screen`). Pointer/keyboard-focus
      interaction is under `focus`, both off by default (click-to-focus,
      unchanged from before either existed): `follows_mouse`, if true,
      focuses whatever window the pointer is over without needing a click
      (hovering empty space leaves the current focus alone); and
      `mouse_follows_focus`, if true, warps the pointer to the center of a
      window whenever it's focused by something other than the pointer
      itself (switching workspaces, cycling windows, a newly opened window,
      activating a window from the dock). Under `session`, `start_shell`
      (default false), if true, makes the compositor run `systemctl --user
      start <shell_unit>` (default `"desktop-shell.service"`) as the last step
      of bringing up the session, after XWayland is ready and `DISPLAY`/
      `WAYLAND_DISPLAY` are exported, so the shell and everything it launches
      inherit a complete environment; the unit must exist but must not be
      started by anything else. Under `vm`, programs can be started inside
      a QEMU VM from the launcher's VM tabs (Left/Right in the launcher),
      with their windows shown on the desktop like any other. A VM runs one
      program and has its own guest image with only that installed: `programs`
      maps a desktop entry id to its image, in addition to the images the
      system provides in `/etc/ironland-compositor/vm`. The left tab starts a
      throw-away VM (VMs boot a snapshot of the image, so it's never modified);
      the right tab starts a *persistent* one, whose disk and memory are saved
      when the program exits and restored on the next persistent launch of
      that application, keeping its files and starting in about a second (they
      live under `state_dir`, default
      `~/.local/share/ironland-compositor/vm/persistent`). A guest image must
      run an SSH server accepting `ssh_key` for `user` (default `"user"`) and
      have `waypipe` installed. `memory_mb` (default 2048), `cpus` (default
      2), `kvm` (default true), `max_instances` (default 8),
      `startup_timeout_secs` (default 180), `terminal` (the guest's terminal
      for `Terminal=true` entries, default the top-level `terminal`),
      `tor_binary` (the host's Tor client for a VM's Tor-only mode, default
      `"tor"`: it has to be on the compositor's PATH) and
      `extra_qemu_args` tune the rest. Nothing is offered until a program is
      set up. `vm.programs` (a separate NixOS option) builds the guest images;
      `scripts/build-vm-guest` builds one by hand.
    '';
    example = lib.literalExpression ''
      {
        keyboard = {
          layout = "de";
          variant = "nodeadkeys";
        };
        terminal = "alacritty";
        shortcuts = {
          # Overrides just this one binding; every other shortcut keeps
          # its built-in default.
          open_browser = [ "super+b" ];
        };
        outputs = {
          "eDP-1".primary = true;
          "HDMI-A-1".position.right_of = "eDP-1";
          # "DP-1".mirror_of = "eDP-1";
        };
      }
    '';
  };

  # PAM stack the screen lock (Super+L by default) checks the password
  # against; the compositor authenticates as the user it runs as, using the
  # service name `ironland-compositor` (see `src/ui/lock.rs`).
  config.security.pam.services.ironland-compositor = { };

  config.services.ironland-compositor.vm.images = lib.mapAttrs (
    name: program:
    let
      guest = import (pkgs.path + "/nixos/lib/eval-config.nix") {
        system = pkgs.stdenv.hostPlatform.system;
        modules = [
          ./vm-guest.nix
          {
            ironland.vmGuest.user = cfg.vm.user;
            ironland.vmGuest.packages = program.packages;
          }
        ];
      };
      images = guest.config.system.build.images.qemu;
    in
    # The image builder emits a directory holding the one qcow2.
    pkgs.runCommand "ironland-vm-${name}.qcow2" { } ''
      ln -s ${images}/*.qcow2 $out
    ''
  ) cfg.vm.programs;

  # Not `settings.vm.programs`: a user's own config.toml replaces the one in
  # /etc wholesale, which would hide the images. The compositor looks here
  # for programs besides those in `[vm.programs]`
  # (`ironland_config::SYSTEM_VM_DIR`).
  config.environment.etc = lib.mkMerge [
    (lib.mkIf cfg.vm.enable (
      lib.mapAttrs' (
        name: image: lib.nameValuePair "ironland-compositor/vm/${name}.qcow2" { source = image; }
      ) cfg.vm.images
    ))
    {
      "ironland-compositor/config.toml".source =
        settingsFormat.generate "ironland-compositor-config.toml" cfg.settings;
    }
  ];

  config.services.ironland-compositor.settings.vm = lib.mkIf cfg.vm.enable {
    user = cfg.vm.user;
  };
}

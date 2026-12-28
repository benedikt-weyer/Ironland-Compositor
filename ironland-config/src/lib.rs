//! Config schema and file I/O for ironland-compositor's `config.toml`.
//!
//! Settings are read from the first of these that exists, in order:
//!
//! 1. `$IRONLAND_COMPOSITOR_CONFIG` (an explicit path, mainly for testing)
//! 2. `$XDG_CONFIG_HOME/ironland-compositor/config.toml` (or `~/.config/...`)
//! 3. `/etc/ironland-compositor/config.toml` (written by the NixOS module)
//!
//! None of these existing is not an error: callers fall back to the
//! defaults below, which reproduce the shortcuts that used to be
//! hardcoded. A malformed file is reported to the caller rather than
//! silently ignored here - [`Config::load`] logs and falls back to
//! defaults (matching the compositor's own live-reload tolerance), while
//! [`Config::try_load`] surfaces the parse error for a caller (`ironlandctl`,
//! the settings GUI) that wants to tell the user about it instead.
//!
//! This crate is deliberately free of any Wayland/smithay dependency so it
//! can be shared, as a lightweight build, between the compositor itself,
//! `ironlandctl`, and the settings GUI (`gui-settings`). Anything that needs
//! a keysym or geometry type - parsing a keybinding spec into a
//! modifiers+keysym pair, resolving an output's on-screen position - lives
//! in the compositor crate's own `src/keybindings.rs` instead, built on top
//! of the plain-data types here.
//!
//! The `tools` feature adds what only the two editors need, not the
//! compositor: writing a config back into `config.toml` without losing the
//! user's comments ([`edit`]), listing connected monitors ([`detect`]) and
//! listing `systemd --user` services ([`units`]).

#[cfg(feature = "tools")]
pub mod detect;
#[cfg(feature = "tools")]
pub mod edit;
pub mod tablets;
#[cfg(feature = "tools")]
pub mod units;

use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

/// What the Caps Lock key is reassigned to. Applied as an extra XKB option
/// on top of [`KeyboardSettings::options`], so it can be toggled without
/// hand-editing the options string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CapsLockRemap {
    /// Caps Lock keeps its normal behavior.
    #[default]
    Off,
    /// Caps Lock acts as an additional Ctrl key (`ctrl:nocaps`).
    Ctrl,
    /// Caps Lock acts as the Level-3 shift, i.e. AltGr (`lv3:caps_switch`).
    Level3,
}

impl CapsLockRemap {
    /// The XKB option implementing this remap, if any.
    pub fn xkb_option(self) -> Option<&'static str> {
        match self {
            CapsLockRemap::Off => None,
            CapsLockRemap::Ctrl => Some("ctrl:nocaps"),
            CapsLockRemap::Level3 => Some("lv3:caps_switch"),
        }
    }
}

/// Keyboard layout settings, passed straight through to xkbcommon.
///
/// An empty string for any field means "let xkbcommon fall back to its
/// `XKB_DEFAULT_*` environment variables / built-in default".
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct KeyboardSettings {
    pub rules: String,
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: String,
    /// Reassigns Caps Lock; see [`CapsLockRemap`].
    pub caps_lock: CapsLockRemap,
}

/// Where to place an output relative to another one, or at an explicit
/// logical position. The compositor closes gaps between monitors and shifts
/// the whole layout so nothing ends up at negative coordinates. Kept separate from [`OutputSettings::mirror_of`]:
/// mirroring takes priority over `position` when both are set for the same
/// output.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum OutputPosition {
    RightOf { right_of: String },
    LeftOf { left_of: String },
    Above { above: String },
    Below { below: String },
    Absolute { x: i32, y: i32 },
}

/// Per-output settings, keyed by connector name (e.g. `"eDP-1"`,
/// `"HDMI-A-1"`) in the `[outputs.*]` config table.
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(default)]
pub struct OutputSettings {
    /// Marks this the primary monitor. At most one output should set this;
    /// if several do, which one wins is unspecified.
    pub primary: bool,
    /// Requested vertical refresh rate in millihertz. The compositor picks
    /// the closest advertised rate at the monitor's preferred resolution.
    pub refresh_rate: Option<i32>,
    /// Name of another output to duplicate ("mirror"/"clone" this one onto),
    /// by placing this output at that output's position. Takes priority over
    /// `position`.
    pub mirror_of: Option<String>,
    /// Where to place this output when it isn't mirroring another one.
    /// Defaults to auto-placement (stacked to the right of every other
    /// placed output), matching pre-existing behavior.
    pub position: Option<OutputPosition>,
    /// How far the picture is turned, for a monitor that isn't mounted
    /// upright. Pen and touch devices on the monitor follow it.
    pub rotation: Rotation,
    /// Leaves this monitor out of the shared workspace switching of
    /// [`WorkspaceMode::Combined`]: it stays on its workspace when the other
    /// monitors switch, and is switched on its own. No effect in
    /// [`WorkspaceMode::PerMonitor`], where every monitor is like that.
    pub detached_workspaces: bool,
}

/// A clockwise rotation, written in degrees: 0, 90, 180 or 270.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(try_from = "u16", into = "u16")]
pub enum Rotation {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [
        Rotation::None,
        Rotation::Quarter,
        Rotation::Half,
        Rotation::ThreeQuarters,
    ];

    pub fn degrees(self) -> u16 {
        match self {
            Rotation::None => 0,
            Rotation::Quarter => 90,
            Rotation::Half => 180,
            Rotation::ThreeQuarters => 270,
        }
    }

    /// Whether this swaps width and height.
    pub fn is_sideways(self) -> bool {
        matches!(self, Rotation::Quarter | Rotation::ThreeQuarters)
    }
}

impl From<Rotation> for u16 {
    fn from(rotation: Rotation) -> u16 {
        rotation.degrees()
    }
}

impl TryFrom<u16> for Rotation {
    type Error = String;

    fn try_from(degrees: u16) -> Result<Self, String> {
        Rotation::ALL
            .into_iter()
            .find(|rotation| rotation.degrees() == degrees)
            .ok_or_else(|| format!("rotation must be 0, 90, 180 or 270, got {degrees}"))
    }
}

impl std::str::FromStr for Rotation {
    type Err = String;

    fn from_str(degrees: &str) -> Result<Self, String> {
        degrees
            .parse::<u16>()
            .map_err(|_| format!("rotation must be 0, 90, 180 or 270, got {degrees}"))?
            .try_into()
    }
}

/// Settings of one pen or touch device, in `[input_devices."<name>"]`.
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(default)]
pub struct InputDeviceSettings {
    /// Connector name of the monitor the device points at. Unset, or while
    /// that monitor isn't connected, one is picked automatically.
    pub output: Option<String>,
    /// How far the device's input is turned, on top of its monitor's own
    /// rotation (which it always follows).
    pub rotation: Rotation,
}

/// Whether workspaces are independent per output ("split") or shared across
/// every connected output ("combined", i.e. switching workspaces moves every
/// monitor to the same slot at once, GNOME-style). Single monitors can be left
/// out of that, see [`OutputSettings::detached_workspaces`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    PerMonitor,
    Combined,
}

/// Axis windows slide along during an animated workspace switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTransitionAxis {
    #[default]
    Horizontal,
    Vertical,
}

/// Workspace settings: how many virtual desktops exist, whether outputs
/// share them or each gets their own, and whether the on-screen dot
/// indicator (shown briefly on switch) is enabled.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct WorkspaceSettings {
    pub mode: WorkspaceMode,
    /// How many workspaces each output (or the whole session, in `Combined`
    /// mode) starts with.
    pub count: usize,
    /// If true, the workspace count isn't fixed at `count`: switching or
    /// moving a window past the last workspace creates a new one on demand,
    /// and trailing empty workspaces are dropped again automatically.
    pub dynamic: bool,
    /// Whether to flash a row of dots (like GNOME's workspace switcher) on
    /// screen briefly whenever the active workspace changes.
    pub overlay: bool,
    /// How long windows take to slide to/from the next workspace on a
    /// switch, in milliseconds. `0` disables the animation - the switch is
    /// instant, as it was before this setting existed.
    pub transition_ms: u32,
    /// Axis the slide animation moves along.
    pub transition_axis: WorkspaceTransitionAxis,
    /// Whether a disconnected monitor's workspaces, windows and window
    /// positions are kept alive (parked, hidden) while it's unplugged -
    /// even if that was the last monitor - and restored when a monitor
    /// shows up again on the same connector. If false, a disconnected
    /// monitor's state is dropped and its windows are moved onto whichever
    /// monitor is left.
    pub keep_disconnected: bool,
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        WorkspaceSettings {
            mode: WorkspaceMode::default(),
            count: 4,
            dynamic: false,
            overlay: true,
            transition_ms: 220,
            transition_axis: WorkspaceTransitionAxis::default(),
            keep_disconnected: true,
        }
    }
}

/// Mouse cursor settings. For the theme, `None` means "fall back to the
/// `XCURSOR_THEME`/`XCURSOR_SIZE` environment variable, or the compositor's
/// own built-in default if that isn't set either".
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(default)]
pub struct CursorSettings {
    pub theme: Option<String>,
    pub size: Option<u32>,
    /// Whether the cursor goes back to where it was before a pen was used,
    /// once the pen leaves the tablet's range.
    pub return_after_pen: bool,
}

/// Bouncy grow-in/reflow animation for windows entering or leaving the
/// automatic tiling layout (see `shell::tiling` in the compositor crate -
/// this crate only carries the plain setting, not the animation itself).
/// Off by default, like every other opt-in visual effect this compositor
/// ships (see [`BlurSettings`], [`CornersSettings`]).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct WindowAnimationSettings {
    pub enabled: bool,
    /// How long the grow-in/reflow animation takes, in milliseconds. `0`
    /// disables it even if `enabled` is true.
    pub duration_ms: u32,
}

impl Default for WindowAnimationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            duration_ms: 260,
        }
    }
}

/// Background blur shown through translucent application surfaces.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct BlurSettings {
    pub enabled: bool,
    /// Gaussian standard deviation in logical pixels.
    pub radius: u32,
}

impl Default for BlurSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 12,
        }
    }
}

/// Rounded corners on window content, drawn via a GLES shader. Off by
/// default, matching the sharp-cornered windows this compositor had before
/// the feature existed.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct CornersSettings {
    pub enabled: bool,
    /// Corner radius in logical pixels.
    pub radius: u32,
}

impl Default for CornersSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 12,
        }
    }
}

/// Space between tiled windows, and between tiled windows and the output
/// edges. Both default to reproducing this compositor's hardcoded behavior
/// before either was configurable: an 8px gap between windows, and no gap
/// at the screen edge.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct GapsSettings {
    pub inner: u32,
    pub outer: u32,
}

impl Default for GapsSettings {
    fn default() -> Self {
        Self { inner: 8, outer: 0 }
    }
}

/// A highlight border drawn around the currently focused window only (not
/// every tiled window). Off by default. `gradient_color` unset draws a
/// solid `color` border; set, it draws a two-stop linear gradient from
/// `color` to `gradient_color` along `angle` degrees, similar to
/// Hyprland's `col.active_border`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct BorderSettings {
    pub enabled: bool,
    /// Border thickness in logical pixels.
    pub thickness: u32,
    /// `#rrggbb` or `#rrggbbaa`.
    pub color: String,
    /// `#rrggbb` or `#rrggbbaa`; unset means a solid `color` border.
    pub gradient_color: Option<String>,
    /// Gradient direction in degrees. Ignored when `gradient_color` is unset.
    pub angle: f32,
}

impl Default for BorderSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            thickness: 2,
            color: "#89b4fa".to_string(),
            gradient_color: None,
            angle: 45.0,
        }
    }
}

/// Pointer/keyboard-focus interaction. Both default off, matching the
/// click-to-focus behavior this compositor had before either existed.
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(default)]
pub struct FocusSettings {
    /// If true, moving the pointer over a window focuses it, without
    /// needing a click. Hovering empty space (no window under the
    /// pointer) leaves the current focus alone rather than clearing it.
    pub follows_mouse: bool,
    /// If true, a focus change that didn't come from the pointer itself
    /// (switching workspaces, cycling windows, a newly mapped window
    /// taking focus, activating a window from the dock) warps the pointer
    /// to the center of the newly focused window.
    pub mouse_follows_focus: bool,
}

/// Screen lock behaviour (see `src/ui/lock.rs` in the compositor).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct LockSettings {
    /// Lock the screen automatically when the laptop lid is closed.
    pub lock_on_lid_close: bool,
}

impl Default for LockSettings {
    fn default() -> Self {
        Self {
            lock_on_lid_close: true,
        }
    }
}

/// Session bring-up: whether the compositor itself starts the desktop shell
/// once the session is ready (see `src/backend/session.rs`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct SessionSettings {
    /// If true, the compositor runs `systemctl --user start <shell_unit>` as
    /// the last step of announcing the session - i.e. after `DISPLAY` and
    /// `WAYLAND_DISPLAY` have been exported, so the shell (and everything it
    /// launches) inherits a complete environment. Off by default: the shell
    /// is then expected to be started by whatever launched the compositor.
    pub start_shell: bool,
    /// The `systemd --user` service that is the desktop shell, e.g.
    /// `desktop-shell.service`. Only used when `start_shell` is true.
    pub shell_unit: String,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            start_shell: false,
            shell_unit: "desktop-shell.service".to_string(),
        }
    }
}

/// Saving the desktop layout and bringing it back at the next login (see
/// `shell::session_restore` in the compositor crate).
///
/// The compositor keeps `session.json` in `$XDG_STATE_HOME/ironland-compositor`
/// up to date (workspaces, where every window sits, how to start its app) and,
/// when it starts, relaunches those apps and puts their windows back.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct SessionRestoreSettings {
    /// Master switch: neither saves nor restores when off.
    pub enabled: bool,
    /// How long the layout has to stay unchanged before it is written out.
    /// Also what keeps a logout (every window closing at once) from
    /// overwriting the saved layout with an empty one.
    pub save_delay_ms: u32,
    /// How long after the session came up the apps are started, so the shell
    /// and the portals are ready for them.
    pub restore_delay_ms: u32,
    /// How long a started app has to show its window before its place is
    /// given up on.
    pub claim_timeout_secs: u32,
    /// App ids that are never saved or restored (matched case-insensitively).
    pub exclude_app_ids: Vec<String>,
    /// Whether persistent VMs are started again too (throw-away VMs never
    /// are: they hold nothing worth coming back to).
    pub restore_vms: bool,
}

impl Default for SessionRestoreSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            save_delay_ms: 3000,
            restore_delay_ms: 1500,
            claim_timeout_secs: 60,
            exclude_app_ids: Vec::new(),
            restore_vms: true,
        }
    }
}

/// Running programs inside QEMU virtual machines whose windows are forwarded
/// to the host desktop (see `shell::vm` in the compositor crate).
///
/// A VM runs **one program**, and that program is installed in the VM's own
/// disk image: `programs` maps a desktop entry id to the image built for it,
/// and only those programs can be started in a VM (the launchers list just
/// them under their VM tabs). A throw-away launch boots the image in
/// `-snapshot` mode so nothing the guest writes ever reaches it, and any
/// number of VMs can share one image. The guest must run an SSH server (key
/// authentication, reachable as `user` with `ssh_key`) and have `waypipe`
/// installed; the compositor then runs `waypipe ssh` against it, which turns
/// the guest application's Wayland windows into ordinary host windows.
///
/// Off until a program is configured, either here or through the images the
/// NixOS module links into [`SYSTEM_VM_DIR`].
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct VmSettings {
    /// Programs that can be started in a VM: desktop entry id (with or
    /// without `.desktop`) -> the bootable guest disk image (qcow2 or raw)
    /// with exactly that program installed. Adds to (and, for the same id,
    /// overrides) the images found in [`SYSTEM_VM_DIR`].
    pub programs: BTreeMap<String, String>,
    /// Guest RAM, in MiB.
    pub memory_mb: u32,
    /// Guest virtual CPU count.
    pub cpus: u32,
    /// Guest account `waypipe ssh` logs in as.
    pub user: String,
    /// Private key authorized for `user` inside the guest. `None` lets ssh
    /// pick from the usual places (ssh-agent, `~/.ssh/id_*`).
    pub ssh_key: Option<String>,
    /// Public key(s) the guest should accept for `user`, as in an
    /// `authorized_keys` file (one per line). The compositor hands them to the
    /// guest at boot, so the image needn't have a key baked in.
    pub public_key: Option<String>,
    /// File holding the public key(s), like `public_key`. When neither is
    /// set, the key is `<ssh_key>.pub`, else `~/.ssh/id_ed25519.pub` plus
    /// whatever the ssh-agent (`$SSH_AUTH_SOCK`) holds.
    pub public_key_file: Option<String>,
    /// Use KVM acceleration. Turn off only where /dev/kvm isn't available
    /// (the guest then runs under plain emulation, far slower).
    pub kvm: bool,
    /// Most VMs allowed to run at once; further launches are refused until
    /// one exits. Every VM costs `memory_mb` of host RAM.
    pub max_instances: u32,
    /// How long a VM may take, from being started, to get its application's
    /// first window on screen (guest boot, SSH login and program start-up
    /// together) before it's given up on and shut down, in seconds.
    pub startup_timeout_secs: u32,
    /// Terminal emulator (inside the guest) used for desktop entries marked
    /// `Terminal=true`. `None` falls back to the top-level `terminal` setting.
    pub terminal: Option<String>,
    /// Extra arguments appended to the `qemu-system-x86_64` command line,
    /// e.g. `["-cpu", "host"]` or `["-device", "virtio-rng-pci"]`.
    pub extra_qemu_args: Vec<String>,
    /// Where persistent VMs (launched with the launcher's Right key rather
    /// than Left) keep their disk overlay and saved state, one directory per
    /// application. `None` uses `$XDG_DATA_HOME/ironland-compositor/vm/persistent`.
    pub state_dir: Option<String>,
    /// The Tor client (`tor`) the VMs' Tor-only mode goes through. Started by
    /// the compositor, on the host and outside every VM, when a VM first
    /// switches to Tor, and stopped when none uses it.
    pub tor_binary: String,
}

impl Default for VmSettings {
    fn default() -> Self {
        Self {
            programs: BTreeMap::new(),
            memory_mb: 2048,
            cpus: 2,
            user: "user".to_string(),
            ssh_key: None,
            public_key: None,
            public_key_file: None,
            kvm: true,
            max_instances: 8,
            startup_timeout_secs: 180,
            terminal: None,
            extra_qemu_args: Vec::new(),
            state_dir: None,
            tor_binary: "tor".to_string(),
        }
    }
}

/// Where the NixOS module (`services.ironland-compositor.vm.programs`) links
/// the guest images it builds, one `<desktop entry id>.qcow2` per program.
/// Found independently of `config.toml` because a user's own config file
/// replaces `/etc`'s wholesale, which would otherwise hide the images the
/// system provides.
pub const SYSTEM_VM_DIR: &str = "/etc/ironland-compositor/vm";

/// A desktop entry id without its `.desktop` suffix, the form VM programs are
/// keyed by.
pub fn program_id(entry_id: &str) -> &str {
    entry_id.strip_suffix(".desktop").unwrap_or(entry_id)
}

impl VmSettings {
    /// Every program that can be started in a VM, with its image: those in
    /// `programs`, over the images in `system_dir` (named
    /// `<desktop entry id>.qcow2`; a dangling link doesn't count). Keys have
    /// no `.desktop` suffix and blank paths are dropped.
    pub fn programs_in(&self, system_dir: &std::path::Path) -> BTreeMap<String, String> {
        let mut programs = BTreeMap::new();
        if let Ok(dir) = std::fs::read_dir(system_dir) {
            for file in dir.flatten() {
                let path = file.path();
                let Some(id) = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(".qcow2"))
                else {
                    continue;
                };
                if !id.is_empty() && path.exists() {
                    programs.insert(id.to_string(), path.to_string_lossy().into_owned());
                }
            }
        }
        for (id, image) in &self.programs {
            let (id, image) = (program_id(id.trim()), image.trim());
            if !id.is_empty() && !image.is_empty() {
                programs.insert(id.to_string(), image.to_string());
            }
        }
        programs
    }

    /// [`Self::programs_in`] for the system directory.
    pub fn all_programs(&self) -> BTreeMap<String, String> {
        self.programs_in(std::path::Path::new(SYSTEM_VM_DIR))
    }

    /// The guest image with the program for desktop entry `entry_id` (with or
    /// without `.desktop`) installed, if it can be started in a VM.
    pub fn image_for(&self, entry_id: &str) -> Option<String> {
        self.all_programs().remove(program_id(entry_id))
    }

    /// Whether any program can be started in a VM.
    pub fn is_configured(&self) -> bool {
        !self.all_programs().is_empty()
    }
}

/// Where the FPS/frame-time overlay is anchored on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OverlayPosition {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

/// On-screen FPS overlay and frame stutter analytics. Off by default -
/// purely a diagnostic tool, not something that should draw over a user's
/// session unasked.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PerformanceSettings {
    /// Draws a small per-output overlay with the current FPS, last frame
    /// time, and a running stutter count.
    pub fps_overlay: bool,
    /// Screen corner the overlay is anchored to.
    pub fps_overlay_position: OverlayPosition,
    /// Frame time, in milliseconds, above which a frame counts as a
    /// "stutter" (shown in the overlay and, if `stutter_log` is on, logged).
    /// `0.0` (the default) picks this automatically as 1.5x the expected
    /// frame time for the output's current refresh rate (falling back to
    /// 60Hz if that isn't known yet).
    pub stutter_threshold_ms: f32,
    /// Whether a detected stutter is also logged via `tracing::warn!`
    /// (`journalctl --user -u ...`, or the terminal under `run`), in
    /// addition to being reflected in the overlay itself.
    pub stutter_log: bool,
    /// How often the FPS overlay's *text* is redrawn, in milliseconds.
    /// Frame timing is still recorded every frame regardless (stutter
    /// detection doesn't depend on this), but rebuilding and re-rasterizing
    /// the overlay's own tiny texture on every single frame is unnecessary
    /// work purely for a number a human is going to glance at, not read at
    /// 180Hz - `0` disables the throttle and redraws every frame, mainly
    /// for comparing against this default while investigating a
    /// suspected-slow render path.
    pub fps_overlay_interval_ms: u32,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            fps_overlay: false,
            fps_overlay_position: OverlayPosition::TopRight,
            stutter_threshold_ms: 0.0,
            stutter_log: true,
            fps_overlay_interval_ms: 500,
        }
    }
}

/// Cinema mode (see the `ironland-cinema-mode-v1` protocol): the glow cast
/// on the dark outputs by the lit output's border.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct CinemaSettings {
    /// Width, in pixels of the lit output, of one color sample along its
    /// edges: one averaged color is taken per this many pixels of each edge
    /// and then spread over the glow's lights (32 per side). Smaller keeps
    /// the position of small bright objects moving along the edge more
    /// exactly (and flickers more with fine detail); beyond a few pixels
    /// it makes no visible difference. Clamped to 1..=512 when used.
    pub edge_sample_px: u32,
    /// How far, in pixels of the lit output, the colors are taken from
    /// inwards of its edges: each is the average of a block this deep (and
    /// `edge_sample_px` wide), so anything thinner than this is diluted.
    /// Smaller sees thin things right at the border (a window border, a
    /// subtitle bar) more strongly but is noisier; larger is calmer and
    /// follows the picture's overall edge colors. `0` picks it from the
    /// output size (1/64 of the shorter side, 4 to 24 pixels). Clamped to
    /// 1..=256 (and to a quarter of the shorter side) when used.
    pub edge_depth_px: u32,
    /// How many times a second, at most, the lit output's border is sampled
    /// (only frames with changes are). Higher follows the picture more
    /// closely but costs more GPU time per second, since each sample reads
    /// the frame back; `0` samples every frame with changes.
    pub sample_rate_hz: u32,
}

impl Default for CinemaSettings {
    fn default() -> Self {
        Self {
            edge_sample_px: 10,
            edge_depth_px: 0,
            sample_rate_hz: 25,
        }
    }
}

/// Key-state overlay for diagnosing stuck/phantom keys (e.g. a Ctrl key that
/// reads as held without being touched). Off by default - purely a
/// diagnostic tool.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct KeyTrackerSettings {
    /// Draws a small overlay listing each tracked key with a pressed/
    /// unpressed keycap icon and its name.
    pub enabled: bool,
    /// xkb keysym names of the keys to track, e.g. `"Control_L"`, `"Shift_R"`,
    /// `"a"` (matched case-insensitively against the key's layout-level-0
    /// symbol, so it follows the active layout/Caps Lock remap).
    pub keys: Vec<String>,
    /// Screen corner the overlay is anchored to.
    pub position: OverlayPosition,
}

impl Default for KeyTrackerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            keys: vec!["Control_L".to_string(), "Control_R".to_string()],
            position: OverlayPosition::TopLeft,
        }
    }
}

/// Who may bring another program's window to the front by naming a process
/// (`ironland-window-activation-v1`, e.g. an agent dashboard jumping to the
/// terminal an agent runs in). See [`WindowActivationSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowActivationPolicy {
    /// Every program may, without asking.
    Allow,
    /// Programs in `allowed` may; any other is asked about once with an
    /// Allow/Deny prompt, remembered until the compositor restarts.
    #[default]
    Prompt,
    /// Only programs in `allowed` may; all others are refused without a
    /// prompt.
    Allowlist,
    /// No program may.
    Deny,
}

/// What [`WindowActivationSettings::decide`] says about one requesting
/// program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationDecision {
    Allow,
    Prompt,
    Deny,
}

/// `[window_activation]`: the permission for focusing a window by process
/// (switching to its workspace). Programs started inside a VM or from a
/// sandbox (security context) never get the protocol, whatever this says.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(default)]
pub struct WindowActivationSettings {
    pub policy: WindowActivationPolicy,
    /// Programs allowed without a prompt (with `prompt` and `allowlist`). An
    /// absolute path matches that executable exactly; anything else is a
    /// program name matched against the executable's file name, Nix's
    /// `.<name>-wrapped` wrapper included (so `agent-beacon` matches
    /// `/nix/store/…-agent-beacon-0.1.0/bin/.agent-beacon-wrapped`).
    pub allowed: Vec<String>,
}

impl WindowActivationSettings {
    /// Whether the program at `exe` (the kernel-resolved executable path of
    /// the requesting client) may activate windows.
    pub fn decide(&self, exe: &str) -> ActivationDecision {
        let listed = self.allowed.iter().any(|entry| program_matches(entry, exe));
        match self.policy {
            WindowActivationPolicy::Allow => ActivationDecision::Allow,
            WindowActivationPolicy::Deny => ActivationDecision::Deny,
            WindowActivationPolicy::Prompt if listed => ActivationDecision::Allow,
            WindowActivationPolicy::Prompt => ActivationDecision::Prompt,
            WindowActivationPolicy::Allowlist if listed => ActivationDecision::Allow,
            WindowActivationPolicy::Allowlist => ActivationDecision::Deny,
        }
    }
}

/// Whether allow-list `entry` names the executable at `exe` (see
/// [`WindowActivationSettings::allowed`]).
fn program_matches(entry: &str, exe: &str) -> bool {
    let entry = entry.trim();
    if entry.is_empty() {
        return false;
    }
    if entry.starts_with('/') {
        return entry == exe;
    }
    let file = exe.rsplit('/').next().unwrap_or(exe);
    file == entry
        || file
            .strip_prefix('.')
            .and_then(|f| f.strip_suffix("-wrapped"))
            .is_some_and(|f| f == entry)
}

/// GUI/CLI-only appearance state: the compositor itself has no notion of a
/// color scheme, so this isn't part of [`Config`] - the compositor's
/// [`RawConfig`]-equivalent parser simply ignores an `[appearance]` table it
/// doesn't know about. Kept in the same `config.toml` purely so a dark/light
/// mode toggle (in `ironlandctl` or the settings GUI) remembers its state
/// across runs.
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(default)]
pub struct AppearanceSettings {
    pub dark_mode: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
struct RawConfig {
    keyboard: KeyboardSettings,
    terminal: Option<String>,
    browser: Option<String>,
    file_manager: Option<String>,
    top_bar: bool,
    wallpaper: Option<String>,
    blur: BlurSettings,
    corners: CornersSettings,
    gaps: GapsSettings,
    border: BorderSettings,
    cursor: CursorSettings,
    focus: FocusSettings,
    lock: LockSettings,
    session: SessionSettings,
    session_restore: SessionRestoreSettings,
    vm: VmSettings,
    performance: PerformanceSettings,
    cinema: CinemaSettings,
    key_tracker: KeyTrackerSettings,
    window_activation: WindowActivationSettings,
    shortcuts: HashMap<String, Vec<String>>,
    gestures: HashMap<String, Vec<String>>,
    outputs: HashMap<String, OutputSettings>,
    input_devices: BTreeMap<String, InputDeviceSettings>,
    workspaces: WorkspaceSettings,
    window_animations: WindowAnimationSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    pub keyboard: KeyboardSettings,
    pub terminal: String,
    /// Command spawned by the `open_browser` action.
    pub browser: String,
    /// Command spawned by the `open_file_manager` action.
    pub file_manager: String,
    /// Whether windows may get a compositor-drawn header bar ("top bar") for
    /// server-side decoration. Off by default: a client asking for
    /// server-side decoration still gets it granted, so it draws no title bar
    /// of its own, but the compositor doesn't draw a header bar either.
    pub top_bar: bool,
    /// Path to an image file (PNG/JPEG/WebP) to use as the desktop
    /// background, scaled and center-cropped to cover each output. `None`
    /// (the default, and also the fallback if the path fails to load) uses
    /// the compositor's built-in default wallpaper.
    pub wallpaper: Option<String>,
    /// Gaussian backdrop blur settings for translucent application windows.
    pub blur: BlurSettings,
    /// Rounded corner settings for window content (see [`CornersSettings`]).
    pub corners: CornersSettings,
    /// Gap between tiled windows and between them and the output edges (see
    /// [`GapsSettings`]).
    pub gaps: GapsSettings,
    /// Highlight border around the focused window (see [`BorderSettings`]).
    pub border: BorderSettings,
    /// Mouse cursor theme/size (see [`CursorSettings`]).
    pub cursor: CursorSettings,
    /// Pointer/keyboard-focus interaction (see [`FocusSettings`]).
    pub focus: FocusSettings,
    /// Screen lock behaviour (see [`LockSettings`]).
    pub lock: LockSettings,
    /// Session bring-up, e.g. starting the shell (see [`SessionSettings`]).
    pub session: SessionSettings,
    /// Saving the layout and restoring it at login (see
    /// [`SessionRestoreSettings`]).
    pub session_restore: SessionRestoreSettings,
    /// Launching programs inside QEMU VMs with host-integrated windows (see
    /// [`VmSettings`]).
    pub vm: VmSettings,
    /// FPS overlay and frame stutter analytics (see [`PerformanceSettings`]).
    pub performance: PerformanceSettings,
    /// Cinema mode's glow (see [`CinemaSettings`]).
    pub cinema: CinemaSettings,
    /// Key-state overlay for finding stuck keys (see [`KeyTrackerSettings`]).
    pub key_tracker: KeyTrackerSettings,
    /// Focusing a window by process (see [`WindowActivationSettings`]).
    pub window_activation: WindowActivationSettings,
    /// action name -> key combos, e.g. `"toggle_launcher" -> ["ctrl+space"]`.
    /// Always fully populated: entries not overridden by the config file
    /// keep their built-in default.
    pub shortcuts: HashMap<String, Vec<String>>,
    /// action name -> touchpad gesture specs, e.g. `"workspace_right" ->
    /// ["swipe:3:left"]` (see [`parse_gesture`] for the spec format). Takes
    /// the same action names as `shortcuts` (including `shortcut:<name>`).
    /// Always fully populated like `shortcuts`: entries not overridden by
    /// the config file keep their built-in default.
    #[serde(default = "default_gestures")]
    pub gestures: HashMap<String, Vec<String>>,
    /// connector name (e.g. `"eDP-1"`) -> settings for that output. Outputs
    /// not present here use [`OutputSettings::default`] (auto-placed,
    /// extended, not primary).
    pub outputs: HashMap<String, OutputSettings>,
    /// pen/touch device name (see [`tablets::hardware_name`]) -> settings for
    /// that device. Devices not listed here use the defaults.
    #[serde(default)]
    pub input_devices: BTreeMap<String, InputDeviceSettings>,
    /// Virtual desktop settings (see [`WorkspaceSettings`]).
    pub workspaces: WorkspaceSettings,
    /// Bouncy grow-in/reflow animation for auto-tiled windows (see
    /// [`WindowAnimationSettings`]).
    pub window_animations: WindowAnimationSettings,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            keyboard: KeyboardSettings::default(),
            terminal: default_terminal(),
            browser: default_browser(),
            file_manager: default_file_manager(),
            top_bar: false,
            wallpaper: None,
            blur: BlurSettings::default(),
            corners: CornersSettings::default(),
            gaps: GapsSettings::default(),
            border: BorderSettings::default(),
            cursor: CursorSettings::default(),
            focus: FocusSettings::default(),
            lock: LockSettings::default(),
            session: SessionSettings::default(),
            session_restore: SessionRestoreSettings::default(),
            vm: VmSettings::default(),
            performance: PerformanceSettings::default(),
            cinema: CinemaSettings::default(),
            key_tracker: KeyTrackerSettings::default(),
            window_activation: WindowActivationSettings::default(),
            shortcuts: default_shortcuts(),
            gestures: default_gestures(),
            outputs: HashMap::new(),
            input_devices: BTreeMap::new(),
            workspaces: WorkspaceSettings::default(),
            window_animations: WindowAnimationSettings::default(),
        }
    }
}

/// [`Config`] plus the GUI/CLI-only [`AppearanceSettings`], as it round-trips
/// through `config.toml` end to end. `ironlandctl`'s `show --json`/
/// `defaults --json`/`apply` and the settings GUI all speak this shape.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FullConfig {
    #[serde(flatten)]
    pub config: Config,
    #[serde(default)]
    pub appearance: AppearanceSettings,
}

fn default_terminal() -> String {
    "weston-terminal".to_string()
}

fn default_browser() -> String {
    "brave".to_string()
}

fn default_file_manager() -> String {
    "iron-file".to_string()
}

/// The shortcuts the compositor shipped with before it became configurable.
/// Kept as the baseline so an empty/missing/partial config file still
/// behaves exactly as before.
pub fn default_shortcuts() -> HashMap<String, Vec<String>> {
    [
        ("quit", vec!["super+alt+backspace", "super+q"]),
        ("run_terminal", vec!["super+c"]),
        ("toggle_launcher", vec!["ctrl+space"]),
        // Fires the shell's own "launcher" shortcut (see caelestia-shell's
        // `modules/Shortcuts.qml`) via the `ironland-shortcuts-v1`
        // `shortcut:<name>` escape hatch - not the compositor's built-in
        // launcher above.
        ("shortcut:launcher", vec!["super"]),
        // Fires the shell's own "screenshot" shortcut (see
        // caelestia-shell-iron's `modules/areapicker/AreaPicker.qml`) the
        // same way - the shell's picker overlay handles whole-display vs.
        // drag-to-select itself.
        ("shortcut:screenshot", vec!["print"]),
        // Hardware media keys, fired to the shell's own named shortcuts
        // (see caelestia-shell-iron's `services/Players.qml` for
        // `mediaToggle`/`mediaPrev`/`mediaNext` and `modules/Shortcuts.qml`
        // for `volumeMute`) the same way as `shortcut:launcher` above.
        // `XF86AudioPlay`/`XF86AudioPause` both map to `mediaToggle` since
        // keyboards vary in which one they actually send for a play/pause
        // key.
        (
            "shortcut:mediaToggle",
            vec!["XF86AudioPlay", "XF86AudioPause"],
        ),
        ("shortcut:mediaPrev", vec!["XF86AudioPrev"]),
        ("shortcut:mediaNext", vec!["XF86AudioNext"]),
        ("shortcut:volumeMute", vec!["XF86AudioMute"]),
        ("open_browser", vec!["super+b"]),
        ("open_file_manager", vec!["super+f"]),
        ("toggle_floating", vec!["super+shift+space"]),
        ("kill_window", vec!["super+x"]),
        // Focus-by-direction lives on `super+shift+<arrow>`; swapping the
        // focused window with its neighbor is `super+shift+alt+<arrow>`
        // (`super+ctrl+<arrow>` moves it to another monitor, below).
        // Bare `super+left/right` switch workspaces (see `workspace_left`/
        // `workspace_right` below).
        ("focus_left", vec!["super+shift+left"]),
        ("focus_right", vec!["super+shift+right"]),
        ("focus_up", vec!["super+shift+up"]),
        ("focus_down", vec!["super+shift+down"]),
        ("swap_left", vec!["super+shift+alt+left"]),
        ("swap_right", vec!["super+shift+alt+right"]),
        ("swap_up", vec!["super+shift+alt+up"]),
        ("swap_down", vec!["super+shift+alt+down"]),
        // Moves the focused window to the adjacent monitor in that direction.
        ("move_monitor_left", vec!["super+ctrl+left"]),
        ("move_monitor_right", vec!["super+ctrl+right"]),
        ("move_monitor_up", vec!["super+ctrl+up"]),
        ("move_monitor_down", vec!["super+ctrl+down"]),
        // Likewise, `resize_left`/`resize_right` moved off `super+alt+left/
        // right`, which now moves the focused window to an adjacent
        // workspace and follows it there (see `move_workspace_left_follow`/
        // `move_workspace_right_follow`).
        ("resize_left", vec!["super+ctrl+shift+left"]),
        ("resize_right", vec!["super+ctrl+shift+right"]),
        ("resize_up", vec!["super+alt+up"]),
        ("resize_down", vec!["super+alt+down"]),
        ("workspace_left", vec!["super+left"]),
        ("workspace_right", vec!["super+right"]),
        // Moves the focused window to an adjacent workspace without
        // switching to it, unlike the `_follow` pair below.
        ("move_workspace_left", vec!["super+ctrl+alt+left"]),
        ("move_workspace_right", vec!["super+ctrl+alt+right"]),
        ("move_workspace_left_follow", vec!["super+alt+left"]),
        ("move_workspace_right_follow", vec!["super+alt+right"]),
        ("scale_up", vec!["super+shift+p"]),
        ("scale_down", vec!["super+shift+m"]),
        ("toggle_preview", vec!["super+shift+w"]),
        ("rotate_output", vec!["super+shift+r"]),
        // Emergency exit from a broken monitor setup; works while locked too.
        ("reset_outputs", vec!["alt+f8"]),
        ("toggle_tint", vec!["super+shift+t"]),
        ("toggle_decorations", vec!["super+shift+d"]),
        // Locks the screen until the user re-enters their password (PAM).
        ("lock_screen", vec!["super+l"]),
        // Opens/closes the workspace overview.
        ("toggle_overview", vec!["super+space"]),
        // Opens/closes the VM overview (running VMs, persisted state, network).
        ("toggle_vm_overview", vec!["super+o"]),
    ]
    .into_iter()
    .map(|(name, keys)| {
        (
            name.to_string(),
            keys.into_iter().map(String::from).collect(),
        )
    })
    .collect()
}

/// Direction of a touchpad swipe, as the direction the fingers travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SwipeDirection {
    Left,
    Right,
    Up,
    Down,
}

/// A touchpad gesture a binding can trigger on. Only discrete, one-shot
/// gestures are bindable: the action fires once when the gesture ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gesture {
    /// Multi-finger swipe, e.g. `swipe:3:left`.
    Swipe {
        fingers: u32,
        direction: SwipeDirection,
    },
    /// Multi-finger pinch, e.g. `pinch:2:in` (fingers moving together) or
    /// `pinch:2:out` (fingers spreading apart).
    Pinch { fingers: u32, zoom_in: bool },
}

impl Gesture {
    /// Number of fingers the gesture needs, used to decide whether the
    /// compositor claims a gesture from the moment it begins.
    pub fn fingers(&self) -> u32 {
        match *self {
            Gesture::Swipe { fingers, .. } | Gesture::Pinch { fingers, .. } => fingers,
        }
    }
}

/// Parses a gesture spec: `swipe:<fingers>:<left|right|up|down>` or
/// `pinch:<fingers>:<in|out>`. Finger count must be 2-5 for pinch and 3-5
/// for swipe (2-finger swipes are scrolling).
pub fn parse_gesture(spec: &str) -> Option<Gesture> {
    let mut parts = spec.split(':').map(|p| p.trim().to_ascii_lowercase());
    let kind = parts.next()?;
    let fingers: u32 = parts.next()?.parse().ok()?;
    let arg = parts.next()?;
    if parts.next().is_some() {
        return None;
    }

    match kind.as_str() {
        "swipe" if (3..=5).contains(&fingers) => {
            let direction = match arg.as_str() {
                "left" => SwipeDirection::Left,
                "right" => SwipeDirection::Right,
                "up" => SwipeDirection::Up,
                "down" => SwipeDirection::Down,
                _ => return None,
            };
            Some(Gesture::Swipe { fingers, direction })
        }
        "pinch" if (2..=5).contains(&fingers) => match arg.as_str() {
            "in" => Some(Gesture::Pinch {
                fingers,
                zoom_in: true,
            }),
            "out" => Some(Gesture::Pinch {
                fingers,
                zoom_in: false,
            }),
            _ => None,
        },
        _ => None,
    }
}

/// Built-in touchpad gestures: three-finger horizontal swipes switch
/// workspaces, with the content following the fingers (swipe left to reveal
/// the workspace on the right).
pub fn default_gestures() -> HashMap<String, Vec<String>> {
    [
        ("workspace_left", vec!["swipe:3:right"]),
        ("workspace_right", vec!["swipe:3:left"]),
    ]
    .into_iter()
    .map(|(name, specs)| {
        (
            name.to_string(),
            specs.into_iter().map(String::from).collect(),
        )
    })
    .collect()
}

/// All action names the compositor understands, for validation and for
/// `ironlandctl`/the settings GUI. Kept next to `default_shortcuts` so the
/// two can't drift.
pub fn known_actions() -> Vec<&'static str> {
    [
        "quit",
        "run_terminal",
        "toggle_launcher",
        "open_browser",
        "open_file_manager",
        "toggle_floating",
        "kill_window",
        "focus_left",
        "focus_right",
        "focus_up",
        "focus_down",
        "swap_left",
        "swap_right",
        "swap_up",
        "swap_down",
        "resize_left",
        "resize_right",
        "resize_up",
        "resize_down",
        "workspace_left",
        "workspace_right",
        "move_workspace_left",
        "move_workspace_right",
        "move_workspace_left_follow",
        "move_workspace_right_follow",
        "move_monitor_left",
        "move_monitor_right",
        "move_monitor_up",
        "move_monitor_down",
        "scale_up",
        "scale_down",
        "toggle_preview",
        "rotate_output",
        "reset_outputs",
        "toggle_tint",
        "toggle_decorations",
        "lock_screen",
        "toggle_overview",
        "toggle_vm_overview",
    ]
    .to_vec()
}

/// True for an action name of the form `"shortcut:<name>"`, the escape
/// hatch that lets `[shortcuts]` bind a key to an `ironland-shortcuts-v1`
/// name instead of one of the compositor's own fixed [`known_actions`].
/// Kept separate from `known_actions` since the set of valid `<name>`s is
/// whatever a client has registered at runtime, not something this module
/// can enumerate.
pub fn is_shortcut_action(action: &str) -> bool {
    action.starts_with("shortcut:")
}

/// The system-wide config file, read when the user has none of their own.
pub const SYSTEM_CONFIG_PATH: &str = "/etc/ironland-compositor/config.toml";

/// The paths the compositor (and `ironlandctl`) check for a config file, in
/// priority order: an explicit test override, the user's own config, then
/// the system-wide file a NixOS module may have written.
pub fn config_search_path() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    if let Ok(explicit) = env::var("IRONLAND_COMPOSITOR_CONFIG") {
        paths.push(PathBuf::from(explicit));
    }

    if let Some(user_path) = user_config_path() {
        paths.push(user_path);
    }

    paths.push(PathBuf::from(SYSTEM_CONFIG_PATH));

    paths
}

/// Where a user's own config lives: `$XDG_CONFIG_HOME/ironland-compositor/
/// config.toml`, falling back to `~/.config/...`. This is deliberately the
/// same path regardless of `$IRONLAND_COMPOSITOR_CONFIG` - that variable is
/// an explicit override for reads (mainly for testing), not somewhere a
/// normal user's edits (via `ironlandctl` or the settings GUI) should land.
/// `None` only if neither `XDG_CONFIG_HOME` nor `HOME` is set.
pub fn user_config_path() -> Option<PathBuf> {
    let config_home = env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| env::var("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok()?;
    Some(config_home.join("ironland-compositor/config.toml"))
}

impl Config {
    /// Loads settings from the first config file found on
    /// [`config_search_path`], falling back to [`Config::default`] if none
    /// exist or the one found doesn't parse.
    pub fn load() -> Config {
        match Self::try_load() {
            Ok((config, path)) => {
                if let Some(path) = path {
                    tracing::info!(path = %path.display(), "Loaded compositor config");
                }
                config
            }
            Err(err) => {
                tracing::warn!(%err, "Failed to load compositor config, using defaults");
                Config::default()
            }
        }
    }

    /// Reads the current effective config without silently replacing a
    /// malformed file with defaults. Live reload uses this so a temporary
    /// typo never wipes the running configuration; it simply retries after
    /// the next file change. `ironlandctl` also uses this directly, to
    /// surface a parse error instead of silently falling back like
    /// [`Config::load`].
    pub fn try_load() -> Result<(Config, Option<PathBuf>), String> {
        for path in config_search_path() {
            let contents = match fs::read_to_string(&path) {
                Ok(contents) => contents,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => {
                    tracing::warn!(path = %path.display(), %err, "Failed to read compositor config, skipping it");
                    continue;
                }
            };

            return match Self::from_toml(&contents) {
                Ok(config) => Ok((config, Some(path))),
                Err(err) => Err(format!("failed to parse {}: {err}", path.display())),
            };
        }

        Ok((Config::default(), None))
    }

    /// Parses the contents of a config file, merged over the built-in
    /// defaults exactly as [`Config::try_load`] does for the file it finds.
    pub fn from_toml(contents: &str) -> Result<Config, toml::de::Error> {
        let raw: RawConfig = toml::from_str(contents)?;

        let mut shortcuts = default_shortcuts();
        shortcuts.extend(raw.shortcuts);

        let mut gestures = default_gestures();
        gestures.extend(raw.gestures);

        Ok(Config {
            keyboard: raw.keyboard,
            terminal: raw.terminal.unwrap_or_else(default_terminal),
            browser: raw.browser.unwrap_or_else(default_browser),
            file_manager: raw.file_manager.unwrap_or_else(default_file_manager),
            top_bar: raw.top_bar,
            wallpaper: raw.wallpaper,
            blur: raw.blur,
            corners: raw.corners,
            gaps: raw.gaps,
            border: raw.border,
            cursor: raw.cursor,
            focus: raw.focus,
            lock: raw.lock,
            session: raw.session,
            session_restore: raw.session_restore,
            vm: raw.vm,
            performance: raw.performance,
            cinema: raw.cinema,
            key_tracker: raw.key_tracker,
            window_activation: raw.window_activation,
            shortcuts,
            gestures,
            outputs: raw.outputs,
            input_devices: raw.input_devices,
            workspaces: raw.workspaces,
            window_animations: raw.window_animations,
        })
    }

    /// Settings for the output named `name`, or the all-default settings
    /// (auto-placed, extended, not primary) if it isn't configured.
    pub fn output_settings(&self, name: &str) -> OutputSettings {
        self.outputs.get(name).cloned().unwrap_or_default()
    }

    /// Puts every monitor back to automatic placement, refresh rate and
    /// rotation. Which one is primary and which ones have their own workspaces
    /// is kept.
    pub fn reset_outputs(&mut self) {
        for settings in self.outputs.values_mut() {
            *settings = OutputSettings {
                primary: settings.primary,
                detached_workspaces: settings.detached_workspaces,
                ..Default::default()
            };
        }
    }

    /// Settings for the pen/touch device named `name`, or the defaults.
    pub fn input_device_settings(&self, name: &str) -> InputDeviceSettings {
        self.input_devices.get(name).cloned().unwrap_or_default()
    }

    /// Name of the output marked `primary = true`, if any. If more than one
    /// is marked primary, which one wins is unspecified.
    pub fn primary_output_name(&self) -> Option<&str> {
        self.outputs
            .iter()
            .find(|(_, settings)| settings.primary)
            .map(|(name, _)| name.as_str())
    }
}

impl AppearanceSettings {
    /// Reads just the `[appearance]` table from the first config file found
    /// on [`config_search_path`] - kept separate from [`Config::try_load`]
    /// since the compositor's own schema has no notion of this table.
    pub fn load() -> AppearanceSettings {
        for path in config_search_path() {
            let Ok(contents) = fs::read_to_string(&path) else {
                continue;
            };
            return Self::from_toml(&contents);
        }
        AppearanceSettings::default()
    }

    /// The `[appearance]` table of a config file's contents; defaults if it
    /// is missing or the file doesn't parse.
    pub fn from_toml(contents: &str) -> AppearanceSettings {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct WithAppearance {
            appearance: AppearanceSettings,
        }
        toml::from_str::<WithAppearance>(contents)
            .map(|w| w.appearance)
            .unwrap_or_default()
    }
}

impl FullConfig {
    /// The effective config plus appearance, exactly as `ironlandctl show`
    /// and the settings GUI see it.
    pub fn load() -> FullConfig {
        FullConfig {
            config: Config::load(),
            appearance: AppearanceSettings::load(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_shortcuts_override_only_the_named_action() {
        let mut shortcuts = HashMap::new();
        shortcuts.insert("quit".to_string(), vec!["ctrl+alt+q".to_string()]);
        let raw = RawConfig {
            keyboard: KeyboardSettings::default(),
            terminal: None,
            browser: None,
            file_manager: None,
            top_bar: false,
            wallpaper: None,
            blur: BlurSettings::default(),
            corners: CornersSettings::default(),
            gaps: GapsSettings::default(),
            border: BorderSettings::default(),
            cursor: CursorSettings::default(),
            focus: FocusSettings::default(),
            lock: LockSettings::default(),
            session: SessionSettings::default(),
            session_restore: SessionRestoreSettings::default(),
            vm: VmSettings::default(),
            performance: PerformanceSettings::default(),
            cinema: CinemaSettings::default(),
            key_tracker: KeyTrackerSettings::default(),
            window_activation: WindowActivationSettings::default(),
            shortcuts,
            gestures: HashMap::new(),
            outputs: HashMap::new(),
            input_devices: BTreeMap::new(),
            workspaces: WorkspaceSettings::default(),
            window_animations: WindowAnimationSettings::default(),
        };

        let mut merged = default_shortcuts();
        merged.extend(raw.shortcuts);

        assert_eq!(merged["quit"], vec!["ctrl+alt+q"]);
        assert_eq!(merged["toggle_launcher"], vec!["ctrl+space"]);
    }

    #[test]
    fn unknown_tables_are_ignored() {
        // `[appearance]` is written by `ironlandctl`/the settings GUI for
        // their own dark-mode toggle, which the compositor itself has no
        // use for. Serde's default behavior (no `deny_unknown_fields`) is
        // what makes this safe to add there without needing a matching
        // field in `RawConfig`.
        let raw: Result<RawConfig, _> = toml::from_str("[appearance]\ndark_mode = true\n");
        assert!(raw.is_ok(), "unexpected parse error: {:?}", raw.err());
    }

    #[test]
    fn top_bar_defaults_to_disabled_but_can_be_enabled() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert!(!raw.top_bar);

        let raw: RawConfig = toml::from_str("top_bar = true").unwrap();
        assert!(raw.top_bar);
    }

    #[test]
    fn wallpaper_defaults_to_none_but_can_be_set() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.wallpaper, None);

        let raw: RawConfig = toml::from_str(r#"wallpaper = "/home/user/wallpaper.png""#).unwrap();
        assert_eq!(raw.wallpaper.as_deref(), Some("/home/user/wallpaper.png"));
    }

    #[test]
    fn parses_relative_and_absolute_positions() {
        let toml = r#"
            [outputs."HDMI-A-1"]
            position = { right_of = "eDP-1" }

            [outputs."DP-1"]
            position = { x = 100, y = 200 }

            [outputs."eDP-1"]
            primary = true
        "#;
        let raw: RawConfig = toml::from_str(toml).unwrap();
        assert_eq!(
            raw.outputs["HDMI-A-1"].position,
            Some(OutputPosition::RightOf {
                right_of: "eDP-1".to_string()
            })
        );
        assert_eq!(
            raw.outputs["DP-1"].position,
            Some(OutputPosition::Absolute { x: 100, y: 200 })
        );
        assert!(raw.outputs["eDP-1"].primary);
    }

    #[test]
    fn workspace_settings_default_to_split_per_monitor() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.workspaces, WorkspaceSettings::default());
        assert_eq!(raw.workspaces.mode, WorkspaceMode::PerMonitor);
        assert_eq!(raw.workspaces.count, 4);
        assert!(!raw.workspaces.dynamic);
        assert!(raw.workspaces.overlay);
        assert!(raw.workspaces.keep_disconnected);
    }

    #[test]
    fn output_refresh_rate_parses_in_millihertz() {
        let raw: RawConfig = toml::from_str("[outputs.DP-1]\nrefresh_rate = 144000\n").unwrap();
        assert_eq!(raw.outputs["DP-1"].refresh_rate, Some(144_000));
    }

    #[test]
    fn rotations_parse_in_degrees_and_reject_the_rest() {
        let parse = |degrees: &str| {
            Config::from_toml(&format!(
                "[outputs.DP-1]\nrotation = {degrees}\n[input_devices.Pen]\nrotation = {degrees}\n"
            ))
        };
        for rotation in Rotation::ALL {
            let config = parse(&rotation.degrees().to_string()).unwrap();
            assert_eq!(config.output_settings("DP-1").rotation, rotation);
            assert_eq!(config.input_device_settings("Pen").rotation, rotation);
        }
        assert!(parse("45").is_err());
    }

    #[test]
    fn blur_defaults_off_and_parses() {
        assert_eq!(
            BlurSettings::default(),
            BlurSettings {
                enabled: false,
                radius: 12
            }
        );
        let raw: RawConfig = toml::from_str("[blur]\nenabled = true\nradius = 20\n").unwrap();
        assert_eq!(
            raw.blur,
            BlurSettings {
                enabled: true,
                radius: 20
            }
        );
    }

    #[test]
    fn window_animations_default_off_and_parse() {
        assert_eq!(
            WindowAnimationSettings::default(),
            WindowAnimationSettings {
                enabled: false,
                duration_ms: 260
            }
        );
        let raw: RawConfig =
            toml::from_str("[window_animations]\nenabled = true\nduration_ms = 400\n").unwrap();
        assert_eq!(
            raw.window_animations,
            WindowAnimationSettings {
                enabled: true,
                duration_ms: 400
            }
        );
    }

    #[test]
    fn corners_default_off_and_parse() {
        assert_eq!(
            CornersSettings::default(),
            CornersSettings {
                enabled: false,
                radius: 12
            }
        );
        let raw: RawConfig = toml::from_str("[corners]\nenabled = true\nradius = 8\n").unwrap();
        assert_eq!(
            raw.corners,
            CornersSettings {
                enabled: true,
                radius: 8
            }
        );
    }

    #[test]
    fn cursor_settings_default_to_none_but_can_be_set() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.cursor, CursorSettings::default());
        assert_eq!(raw.cursor.theme, None);
        assert_eq!(raw.cursor.size, None);

        let raw: RawConfig = toml::from_str("[cursor]\ntheme = \"Adwaita\"\nsize = 32\n").unwrap();
        assert_eq!(raw.cursor.theme.as_deref(), Some("Adwaita"));
        assert_eq!(raw.cursor.size, Some(32));
    }

    #[test]
    fn lock_on_lid_close_defaults_on_and_can_be_disabled() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert!(raw.lock.lock_on_lid_close);
        let raw: RawConfig = toml::from_str("[lock]\nlock_on_lid_close = false").unwrap();
        assert!(!raw.lock.lock_on_lid_close);
    }

    #[test]
    fn focus_settings_default_off_and_parse() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.focus, FocusSettings::default());
        assert!(!raw.focus.follows_mouse);
        assert!(!raw.focus.mouse_follows_focus);

        let raw: RawConfig =
            toml::from_str("[focus]\nfollows_mouse = true\nmouse_follows_focus = true\n").unwrap();
        assert!(raw.focus.follows_mouse);
        assert!(raw.focus.mouse_follows_focus);
    }

    #[test]
    fn workspace_settings_parse_from_config() {
        let toml = r#"
            [workspaces]
            mode = "combined"
            count = 6
            dynamic = true
            overlay = false
        "#;
        let raw: RawConfig = toml::from_str(toml).unwrap();
        assert_eq!(raw.workspaces.mode, WorkspaceMode::Combined);
        assert_eq!(raw.workspaces.count, 6);
        assert!(raw.workspaces.dynamic);
        assert!(!raw.workspaces.overlay);
    }

    #[test]
    fn session_defaults_leave_the_shell_to_the_launcher() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.session, SessionSettings::default());
        assert!(!raw.session.start_shell);
        assert_eq!(raw.session.shell_unit, "desktop-shell.service");
    }

    #[test]
    fn session_restore_is_on_by_default_with_a_save_delay_that_survives_a_logout() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.session_restore, SessionRestoreSettings::default());
        assert!(raw.session_restore.enabled);
        assert!(raw.session_restore.restore_vms);
        assert!(raw.session_restore.exclude_app_ids.is_empty());
        // Long enough that every window of a logout closing at once is never
        // mistaken for a layout worth saving.
        assert!(raw.session_restore.save_delay_ms >= 1000);
    }

    #[test]
    fn session_restore_settings_are_read_from_their_section() {
        let raw: RawConfig = toml::from_str(
            "[session_restore]\nenabled = false\nsave_delay_ms = 500\nexclude_app_ids = [\"steam\", \"Discord\"]\nrestore_vms = false\n",
        )
        .unwrap();
        assert!(!raw.session_restore.enabled);
        assert_eq!(raw.session_restore.save_delay_ms, 500);
        assert_eq!(raw.session_restore.exclude_app_ids, ["steam", "Discord"]);
        assert!(!raw.session_restore.restore_vms);
        // What isn't given keeps its default.
        assert_eq!(raw.session_restore.claim_timeout_secs, 60);
    }

    #[test]
    fn session_shell_can_be_enabled_with_a_custom_unit() {
        let raw: RawConfig =
            toml::from_str("[session]\nstart_shell = true\nshell_unit = \"my-shell.service\"\n")
                .unwrap();
        assert!(raw.session.start_shell);
        assert_eq!(raw.session.shell_unit, "my-shell.service");

        let raw: RawConfig = toml::from_str("[session]\nstart_shell = true\n").unwrap();
        assert_eq!(raw.session.shell_unit, "desktop-shell.service");
    }

    #[test]
    fn vm_has_no_programs_by_default() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.vm, VmSettings::default());
        let empty = std::env::temp_dir().join(format!("ironland-vm-none-{}", std::process::id()));
        assert!(raw.vm.programs_in(&empty).is_empty());
        assert_eq!(raw.vm.memory_mb, 2048);
        assert_eq!(raw.vm.max_instances, 8);
    }

    #[test]
    fn vm_settings_parse_and_keep_unset_fields_at_their_defaults() {
        let raw: RawConfig = toml::from_str(
            "[vm]\nmemory_mb = 4096\nextra_qemu_args = [\"-cpu\", \"host\"]\n\n[vm.programs]\nAlacritty = \"/var/lib/vm/alacritty.qcow2\"\n",
        )
        .unwrap();
        assert_eq!(raw.vm.programs["Alacritty"], "/var/lib/vm/alacritty.qcow2");
        assert_eq!(raw.vm.memory_mb, 4096);
        assert_eq!(raw.vm.cpus, 2);
        assert_eq!(raw.vm.user, "user");
        assert_eq!(raw.vm.extra_qemu_args, vec!["-cpu", "host"]);
    }

    fn system_dir(name: &str, files: &[&str]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ironland-vm-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for file in files {
            fs::write(dir.join(file), "").unwrap();
        }
        dir
    }

    #[test]
    fn programs_come_from_the_system_images_and_the_config() {
        let dir = system_dir(
            "merge",
            &["foot.qcow2", "org.gnome.Calculator.qcow2", "notes.txt"],
        );
        let raw: RawConfig = toml::from_str(
            "[vm.programs]\n\"Alacritty.desktop\" = \"/img/a.qcow2\"\nfoot = \"/img/own-foot.qcow2\"\nblank = \"  \"\n",
        )
        .unwrap();
        let programs = raw.vm.programs_in(&dir);
        assert_eq!(
            programs.keys().map(String::as_str).collect::<Vec<_>>(),
            ["Alacritty", "foot", "org.gnome.Calculator"]
        );
        // The config wins over the system's image for the same program.
        assert_eq!(programs["foot"], "/img/own-foot.qcow2");
        assert_eq!(
            programs["org.gnome.Calculator"],
            dir.join("org.gnome.Calculator.qcow2").to_string_lossy()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_dangling_system_image_link_is_not_a_program() {
        let dir = system_dir("dangling", &[]);
        std::os::unix::fs::symlink("/nonexistent/x.qcow2", dir.join("gone.qcow2")).unwrap();
        assert!(VmSettings::default().programs_in(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn program_ids_ignore_the_desktop_suffix() {
        assert_eq!(program_id("Alacritty.desktop"), "Alacritty");
        assert_eq!(program_id("Alacritty"), "Alacritty");
    }

    #[test]
    fn workspace_keep_disconnected_defaults_on_and_can_be_disabled() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert!(raw.workspaces.keep_disconnected);

        let raw: RawConfig = toml::from_str("[workspaces]\nkeep_disconnected = false\n").unwrap();
        assert!(!raw.workspaces.keep_disconnected);
    }

    #[test]
    fn workspace_transition_axis_defaults_to_horizontal_and_parses() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(
            raw.workspaces.transition_axis,
            WorkspaceTransitionAxis::Horizontal
        );

        let raw: RawConfig =
            toml::from_str("[workspaces]\ntransition_axis = \"vertical\"\n").unwrap();
        assert_eq!(
            raw.workspaces.transition_axis,
            WorkspaceTransitionAxis::Vertical
        );
    }

    #[test]
    fn performance_defaults_off_and_parses() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.performance, PerformanceSettings::default());
        assert!(!raw.performance.fps_overlay);
        assert_eq!(
            raw.performance.fps_overlay_position,
            OverlayPosition::TopRight
        );
        assert_eq!(raw.performance.stutter_threshold_ms, 0.0);
        assert!(raw.performance.stutter_log);
        assert_eq!(raw.performance.fps_overlay_interval_ms, 500);

        let raw: RawConfig = toml::from_str(
            "[performance]\nfps_overlay = true\nfps_overlay_position = \"bottom_left\"\nstutter_threshold_ms = 20.0\nstutter_log = false\nfps_overlay_interval_ms = 1000\n",
        )
        .unwrap();
        assert!(raw.performance.fps_overlay);
        assert_eq!(
            raw.performance.fps_overlay_position,
            OverlayPosition::BottomLeft
        );
        assert_eq!(raw.performance.stutter_threshold_ms, 20.0);
        assert!(!raw.performance.stutter_log);
        assert_eq!(raw.performance.fps_overlay_interval_ms, 1000);
    }

    #[test]
    fn cinema_edge_sample_width_defaults_and_parses() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.cinema, CinemaSettings::default());
        assert_eq!(raw.cinema.edge_sample_px, 10);
        assert_eq!(raw.cinema.sample_rate_hz, 25);
        assert_eq!(raw.cinema.edge_depth_px, 0);

        let raw: RawConfig = toml::from_str(
            "[cinema]\nedge_sample_px = 4\nsample_rate_hz = 60\nedge_depth_px = 8\n",
        )
        .unwrap();
        assert_eq!(raw.cinema.edge_depth_px, 8);
        assert_eq!(raw.cinema.edge_sample_px, 4);
        assert_eq!(raw.cinema.sample_rate_hz, 60);
    }

    #[test]
    fn window_activation_defaults_to_prompt_and_matches_programs() {
        let raw: RawConfig = toml::from_str("").unwrap();
        let settings = raw.window_activation;
        assert_eq!(settings.policy, WindowActivationPolicy::Prompt);
        assert_eq!(
            settings.decide("/usr/bin/agent-beacon"),
            ActivationDecision::Prompt
        );

        let raw: RawConfig = toml::from_str(
            "[window_activation]\npolicy = \"allowlist\"\nallowed = [\"agent-beacon\", \"/opt/x/bin/tool\"]\n",
        )
        .unwrap();
        let s = raw.window_activation;
        assert_eq!(s.policy, WindowActivationPolicy::Allowlist);
        let wrapped = "/nix/store/abc-agent-beacon-0.1.0/bin/.agent-beacon-wrapped";
        assert_eq!(s.decide(wrapped), ActivationDecision::Allow);
        assert_eq!(s.decide("/usr/bin/agent-beacon"), ActivationDecision::Allow);
        assert_eq!(s.decide("/opt/x/bin/tool"), ActivationDecision::Allow);
        // A path entry only matches that exact path, not the same file name elsewhere.
        assert_eq!(s.decide("/tmp/tool"), ActivationDecision::Deny);
        assert_eq!(
            s.decide("/usr/bin/agent-beacon-evil"),
            ActivationDecision::Deny
        );
        assert_eq!(s.decide("/usr/bin/.agent-beacon"), ActivationDecision::Deny);

        let prompt = WindowActivationSettings {
            policy: WindowActivationPolicy::Prompt,
            ..s.clone()
        };
        assert_eq!(prompt.decide(wrapped), ActivationDecision::Allow);
        assert_eq!(prompt.decide("/usr/bin/other"), ActivationDecision::Prompt);
        let allow = WindowActivationSettings {
            policy: WindowActivationPolicy::Allow,
            allowed: vec![],
        };
        assert_eq!(allow.decide("/usr/bin/other"), ActivationDecision::Allow);
        let deny = WindowActivationSettings {
            policy: WindowActivationPolicy::Deny,
            ..s
        };
        assert_eq!(deny.decide(wrapped), ActivationDecision::Deny);
    }

    #[test]
    fn key_tracker_defaults_off_and_parses() {
        let raw: RawConfig = toml::from_str("").unwrap();
        assert_eq!(raw.key_tracker, KeyTrackerSettings::default());
        assert!(!raw.key_tracker.enabled);
        assert_eq!(raw.key_tracker.position, OverlayPosition::TopLeft);

        let raw: RawConfig = toml::from_str(
            "[key_tracker]\nenabled = true\nkeys = [\"Shift_L\"]\nposition = \"bottom_left\"\n",
        )
        .unwrap();
        assert!(raw.key_tracker.enabled);
        assert_eq!(raw.key_tracker.keys, vec!["Shift_L".to_string()]);
        assert_eq!(raw.key_tracker.position, OverlayPosition::BottomLeft);
    }

    #[test]
    fn parses_gesture_specs() {
        assert_eq!(
            parse_gesture("swipe:3:left"),
            Some(Gesture::Swipe {
                fingers: 3,
                direction: SwipeDirection::Left
            })
        );
        assert_eq!(
            parse_gesture(" Pinch:2:IN "),
            Some(Gesture::Pinch {
                fingers: 2,
                zoom_in: true
            })
        );
        assert_eq!(parse_gesture("swipe:2:left"), None);
        assert_eq!(parse_gesture("swipe:3:sideways"), None);
        assert_eq!(parse_gesture("pinch:3:left"), None);
        assert_eq!(parse_gesture("swipe:3"), None);
        assert_eq!(parse_gesture("swipe:3:left:x"), None);
    }

    #[test]
    fn default_gestures_use_known_actions_and_parse() {
        let known = known_actions();
        for (action, specs) in default_gestures() {
            assert!(known.contains(&action.as_str()), "{action}");
            for spec in specs {
                assert!(parse_gesture(&spec).is_some(), "{spec}");
            }
        }
    }

    #[test]
    fn gestures_table_overrides_defaults_per_action() {
        let raw: RawConfig =
            toml::from_str("[gestures]\nworkspace_left = [\"swipe:4:right\"]\n").unwrap();
        let mut merged = default_gestures();
        merged.extend(raw.gestures);
        assert_eq!(merged["workspace_left"], vec!["swipe:4:right"]);
        assert_eq!(merged["workspace_right"], vec!["swipe:3:left"]);
    }

    #[test]
    fn full_config_round_trips_through_json() {
        let full = FullConfig {
            config: Config::default(),
            appearance: AppearanceSettings { dark_mode: true },
        };
        let json = serde_json::to_string(&full).unwrap();
        let back: FullConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(full, back);
    }
}

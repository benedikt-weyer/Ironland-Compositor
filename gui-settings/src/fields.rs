//! Every plain setting the GUI edits, as one table.
//!
//! A [`Field`] knows its label, what kind of control it gets, and how to read
//! and write its value in a [`FullConfig`]. The generic pages, the per-row
//! "reset to default" buttons and the page-wide reset are all built from
//! this, so a setting is added in one place. Monitors and shortcuts have
//! their own pages (`monitors.rs`, `shortcuts.rs`): their rows aren't fixed.

use ironland_config::{CapsLockRemap, FullConfig, WorkspaceTransitionAxis};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    KeyboardLayout,
    KeyboardVariant,
    KeyboardModel,
    KeyboardOptions,
    CapsLock,
    KeyboardRules,
    Terminal,
    Browser,
    FileManager,
    TopBar,
    LockOnLidClose,

    WorkspaceMode,
    WorkspaceCount,
    WorkspaceDynamic,
    WorkspaceOverlay,
    KeepDisconnected,
    TransitionMs,
    TransitionAxis,

    FollowsMouse,
    MouseFollowsFocus,
    KeyTrackerEnabled,
    KeyTrackerKeys,
    ActivationPolicy,
    ActivationAllowed,

    StartShell,
    ShellUnit,
    RestoreEnabled,
    RestoreVms,

    VmUser,
    VmSshKey,
    VmPublicKeyFile,
    VmPublicKey,
    VmMemory,
    VmCpus,
    VmMaxInstances,
    VmKvm,

    DarkMode,
    Wallpaper,
    BlurEnabled,
    BlurRadius,
    CornersEnabled,
    CornersRadius,
    GapsInner,
    GapsOuter,
    BorderEnabled,
    BorderThickness,
    BorderColor,
    BorderGradient,
    BorderAngle,
    CursorTheme,
    CursorSize,
    CursorReturnAfterPen,
}

/// One entry of a [`Kind::Choice`]: the value stored in the config and the
/// label the dropdown shows for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub value: &'static str,
    pub label: &'static str,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label)
    }
}

/// What control a field gets, and how its text is checked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Free text; surrounding whitespace is dropped.
    Text,
    /// Free text where blank means "not set" (`None` in the config).
    OptionalText,
    /// A whole number in `min..=max`.
    Number { min: u64, max: u64 },
    /// Like [`Kind::Number`], but blank means "not set".
    OptionalNumber { min: u64, max: u64 },
    /// A decimal number in `min..max` (the upper bound excluded).
    Float { min: f64, max: f64 },
    /// An on/off switch.
    Toggle,
    /// One of a fixed set of values.
    Choice(&'static [Choice]),
    /// A comma-separated list.
    List,
}

/// A field's value, in the form the controls work with.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Bool(bool),
    Number(Option<u64>),
    Float(f64),
    List(Vec<String>),
}

const CAPS_LOCK: &[Choice] = &[
    Choice {
        value: "off",
        label: "Normal Caps Lock",
    },
    Choice {
        value: "ctrl",
        label: "Ctrl",
    },
    Choice {
        value: "level3",
        label: "Level 3 shift (AltGr)",
    },
];

const WORKSPACE_MODES: &[Choice] = &[
    Choice {
        value: "per_monitor",
        label: "Split per monitor (each screen has its own workspaces)",
    },
    Choice {
        value: "combined",
        label: "Combined across monitors (every screen shows the same workspace)",
    },
];

const TRANSITION_AXES: &[Choice] = &[
    Choice {
        value: "horizontal",
        label: "Horizontal (slide left/right)",
    },
    Choice {
        value: "vertical",
        label: "Vertical (slide up/down)",
    },
];

const ACTIVATION_POLICIES: &[Choice] = &[
    Choice {
        value: "prompt",
        label: "Ask once per program (listed programs without asking)",
    },
    Choice {
        value: "allowlist",
        label: "Only the listed programs",
    },
    Choice {
        value: "allow",
        label: "Every program",
    },
    Choice {
        value: "deny",
        label: "No program",
    },
];

impl Field {
    pub fn label(self) -> &'static str {
        use Field::*;
        match self {
            KeyboardLayout => "Layout",
            KeyboardVariant => "Variant",
            KeyboardModel => "Model",
            KeyboardOptions => "Options",
            CapsLock => "Caps Lock acts as",
            KeyboardRules => "Rules",
            Terminal => "Terminal command",
            Browser => "Browser command",
            FileManager => "File manager command",
            TopBar => "Show top bar (compositor-drawn window title bars)",
            LockOnLidClose => "Lock the screen when the lid closes",

            WorkspaceMode => "Layout",
            WorkspaceCount => "Starting workspace count",
            WorkspaceDynamic => "Grow and shrink the workspace count automatically",
            WorkspaceOverlay => "Show workspace indicator dots on switch",
            KeepDisconnected => "Keep workspaces and windows of disconnected monitors",
            TransitionMs => "Switch animation (ms, 0 = off)",
            TransitionAxis => "Switch animation direction",

            FollowsMouse => "Focus follows mouse",
            MouseFollowsFocus => "Mouse follows focus",
            KeyTrackerEnabled => "Show the key tracker overlay",
            KeyTrackerKeys => "Tracked keys",
            ActivationPolicy => "Programs that may focus other windows",
            ActivationAllowed => "Allowed programs",

            StartShell => "Start the shell from the compositor",
            ShellUnit => "Shell unit",
            RestoreEnabled => "Restore the desktop at login",
            RestoreVms => "Also start persistent VMs again",

            VmUser => "Guest user",
            VmSshKey => "SSH key",
            VmPublicKeyFile => "Public key file",
            VmPublicKey => "Public key",
            VmMemory => "Memory (MiB)",
            VmCpus => "CPUs",
            VmMaxInstances => "Max running VMs",
            VmKvm => "Use KVM acceleration",

            DarkMode => "Dark mode",
            Wallpaper => "Wallpaper",
            BlurEnabled => "Blur behind translucent application windows",
            BlurRadius => "Blur radius",
            CornersEnabled => "Round window corners",
            CornersRadius => "Corner radius",
            GapsInner => "Gap between windows",
            GapsOuter => "Gap to screen edge",
            BorderEnabled => "Highlight the focused window",
            BorderThickness => "Border thickness",
            BorderColor => "Colour",
            BorderGradient => "Gradient colour",
            BorderAngle => "Gradient angle",
            CursorTheme => "Cursor theme",
            CursorSize => "Cursor size",
            CursorReturnAfterPen => "Return cursor after using the pen",
        }
    }

    pub fn placeholder(self) -> &'static str {
        use Field::*;
        match self {
            KeyboardLayout => "e.g. us, de, gb (empty = system default)",
            KeyboardVariant => "e.g. nodeadkeys, dvorak (optional)",
            KeyboardModel => "e.g. pc105 (optional)",
            KeyboardOptions => "e.g. caps:swapescape (optional)",
            KeyboardRules => "advanced: xkb rules file (usually leave empty)",
            Terminal => "command run by the \"Open terminal\" shortcut",
            Browser => "command run by the \"Open browser\" shortcut",
            FileManager => "command run by the \"Open file manager\" shortcut",
            KeyTrackerKeys => "e.g. Control_L, Control_R",
            ActivationAllowed => "e.g. agent-beacon, /usr/bin/tool",
            ShellUnit => "e.g. desktop-shell.service",
            VmUser => "user",
            VmSshKey => "private key (blank: ssh-agent / ~/.ssh)",
            VmPublicKeyFile => "public key file (blank: see below)",
            VmPublicKey => "ssh-ed25519 AAAA… (blank: see below)",
            Wallpaper => "empty = built-in default wallpaper",
            BlurRadius | CornersRadius => "1–50",
            BorderThickness => "0–32",
            BorderColor => "#rrggbb or #rrggbbaa",
            BorderGradient => "empty = solid colour",
            BorderAngle => "0–359 degrees",
            CursorTheme => "e.g. Adwaita, Bibata-Modern-Classic (empty = system default)",
            CursorSize => "empty = system default (usually 24)",
            _ => "",
        }
    }

    pub fn kind(self) -> Kind {
        use Field::*;
        match self {
            KeyboardLayout | KeyboardVariant | KeyboardModel | KeyboardOptions | KeyboardRules
            | Terminal | Browser | FileManager | ShellUnit | VmUser | BorderColor => Kind::Text,
            VmSshKey | VmPublicKeyFile | VmPublicKey | Wallpaper | BorderGradient | CursorTheme => {
                Kind::OptionalText
            }
            TopBar | LockOnLidClose | WorkspaceDynamic | WorkspaceOverlay | KeepDisconnected
            | FollowsMouse | MouseFollowsFocus | KeyTrackerEnabled | StartShell
            | RestoreEnabled | RestoreVms | VmKvm | DarkMode | BlurEnabled | CornersEnabled
            | BorderEnabled | CursorReturnAfterPen => Kind::Toggle,
            CapsLock => Kind::Choice(CAPS_LOCK),
            WorkspaceMode => Kind::Choice(WORKSPACE_MODES),
            TransitionAxis => Kind::Choice(TRANSITION_AXES),
            WorkspaceCount | VmMemory | VmCpus | VmMaxInstances => Kind::Number {
                min: 1,
                max: u64::from(u32::MAX),
            },
            TransitionMs | GapsInner | GapsOuter => Kind::Number {
                min: 0,
                max: u64::from(u32::MAX),
            },
            BlurRadius | CornersRadius => Kind::Number { min: 1, max: 50 },
            BorderThickness => Kind::Number { min: 0, max: 32 },
            CursorSize => Kind::OptionalNumber {
                min: 1,
                max: u64::from(u32::MAX),
            },
            BorderAngle => Kind::Float {
                min: 0.0,
                max: 360.0,
            },
            KeyTrackerKeys | ActivationAllowed => Kind::List,
            ActivationPolicy => Kind::Choice(ACTIVATION_POLICIES),
        }
    }

    pub fn get(self, full: &FullConfig) -> Value {
        use Field::*;
        let cfg = &full.config;
        let text = |s: &str| Value::Text(s.to_string());
        let optional = |s: &Option<String>| Value::Text(s.clone().unwrap_or_default());
        let number = |n: u32| Value::Number(Some(u64::from(n)));
        match self {
            KeyboardLayout => text(&cfg.keyboard.layout),
            KeyboardVariant => text(&cfg.keyboard.variant),
            KeyboardModel => text(&cfg.keyboard.model),
            KeyboardOptions => text(&cfg.keyboard.options),
            CapsLock => text(match cfg.keyboard.caps_lock {
                CapsLockRemap::Off => "off",
                CapsLockRemap::Ctrl => "ctrl",
                CapsLockRemap::Level3 => "level3",
            }),
            KeyboardRules => text(&cfg.keyboard.rules),
            Terminal => text(&cfg.terminal),
            Browser => text(&cfg.browser),
            FileManager => text(&cfg.file_manager),
            TopBar => Value::Bool(cfg.top_bar),
            LockOnLidClose => Value::Bool(cfg.lock.lock_on_lid_close),

            WorkspaceMode => text(match cfg.workspaces.mode {
                ironland_config::WorkspaceMode::PerMonitor => "per_monitor",
                ironland_config::WorkspaceMode::Combined => "combined",
            }),
            WorkspaceCount => Value::Number(Some(cfg.workspaces.count as u64)),
            WorkspaceDynamic => Value::Bool(cfg.workspaces.dynamic),
            WorkspaceOverlay => Value::Bool(cfg.workspaces.overlay),
            KeepDisconnected => Value::Bool(cfg.workspaces.keep_disconnected),
            TransitionMs => number(cfg.workspaces.transition_ms),
            TransitionAxis => text(match cfg.workspaces.transition_axis {
                WorkspaceTransitionAxis::Horizontal => "horizontal",
                WorkspaceTransitionAxis::Vertical => "vertical",
            }),

            FollowsMouse => Value::Bool(cfg.focus.follows_mouse),
            MouseFollowsFocus => Value::Bool(cfg.focus.mouse_follows_focus),
            KeyTrackerEnabled => Value::Bool(cfg.key_tracker.enabled),
            KeyTrackerKeys => Value::List(cfg.key_tracker.keys.clone()),
            ActivationPolicy => text(ironland_config::edit::window_activation_policy_str(
                cfg.window_activation.policy,
            )),
            ActivationAllowed => Value::List(cfg.window_activation.allowed.clone()),

            StartShell => Value::Bool(cfg.session.start_shell),
            ShellUnit => text(&cfg.session.shell_unit),
            RestoreEnabled => Value::Bool(cfg.session_restore.enabled),
            RestoreVms => Value::Bool(cfg.session_restore.restore_vms),

            VmUser => text(&cfg.vm.user),
            VmSshKey => optional(&cfg.vm.ssh_key),
            VmPublicKeyFile => optional(&cfg.vm.public_key_file),
            VmPublicKey => optional(&cfg.vm.public_key),
            VmMemory => number(cfg.vm.memory_mb),
            VmCpus => number(cfg.vm.cpus),
            VmMaxInstances => number(cfg.vm.max_instances),
            VmKvm => Value::Bool(cfg.vm.kvm),

            DarkMode => Value::Bool(full.appearance.dark_mode),
            Wallpaper => optional(&cfg.wallpaper),
            BlurEnabled => Value::Bool(cfg.blur.enabled),
            BlurRadius => number(cfg.blur.radius),
            CornersEnabled => Value::Bool(cfg.corners.enabled),
            CornersRadius => number(cfg.corners.radius),
            GapsInner => number(cfg.gaps.inner),
            GapsOuter => number(cfg.gaps.outer),
            BorderEnabled => Value::Bool(cfg.border.enabled),
            BorderThickness => number(cfg.border.thickness),
            BorderColor => text(&cfg.border.color),
            BorderGradient => optional(&cfg.border.gradient_color),
            BorderAngle => Value::Float(f64::from(cfg.border.angle)),
            CursorTheme => optional(&cfg.cursor.theme),
            CursorSize => Value::Number(cfg.cursor.size.map(u64::from)),
            CursorReturnAfterPen => Value::Bool(cfg.cursor.return_after_pen),
        }
    }

    /// Stores `value` (of the shape [`Field::get`] returns for this field;
    /// anything else is ignored).
    pub fn set(self, full: &mut FullConfig, value: Value) {
        use Field::*;
        let cfg = &mut full.config;
        match (self, value) {
            (KeyboardLayout, Value::Text(v)) => cfg.keyboard.layout = v,
            (KeyboardVariant, Value::Text(v)) => cfg.keyboard.variant = v,
            (KeyboardModel, Value::Text(v)) => cfg.keyboard.model = v,
            (KeyboardOptions, Value::Text(v)) => cfg.keyboard.options = v,
            (CapsLock, Value::Text(v)) => {
                cfg.keyboard.caps_lock = match v.as_str() {
                    "ctrl" => CapsLockRemap::Ctrl,
                    "level3" => CapsLockRemap::Level3,
                    _ => CapsLockRemap::Off,
                }
            }
            (KeyboardRules, Value::Text(v)) => cfg.keyboard.rules = v,
            (Terminal, Value::Text(v)) => cfg.terminal = v,
            (Browser, Value::Text(v)) => cfg.browser = v,
            (FileManager, Value::Text(v)) => cfg.file_manager = v,
            (TopBar, Value::Bool(v)) => cfg.top_bar = v,
            (LockOnLidClose, Value::Bool(v)) => cfg.lock.lock_on_lid_close = v,

            (WorkspaceMode, Value::Text(v)) => {
                cfg.workspaces.mode = if v == "combined" {
                    ironland_config::WorkspaceMode::Combined
                } else {
                    ironland_config::WorkspaceMode::PerMonitor
                }
            }
            (WorkspaceCount, Value::Number(Some(n))) => cfg.workspaces.count = n as usize,
            (WorkspaceDynamic, Value::Bool(v)) => cfg.workspaces.dynamic = v,
            (WorkspaceOverlay, Value::Bool(v)) => cfg.workspaces.overlay = v,
            (KeepDisconnected, Value::Bool(v)) => cfg.workspaces.keep_disconnected = v,
            (TransitionMs, Value::Number(Some(n))) => cfg.workspaces.transition_ms = clamp_u32(n),
            (TransitionAxis, Value::Text(v)) => {
                cfg.workspaces.transition_axis = if v == "vertical" {
                    WorkspaceTransitionAxis::Vertical
                } else {
                    WorkspaceTransitionAxis::Horizontal
                }
            }

            (FollowsMouse, Value::Bool(v)) => cfg.focus.follows_mouse = v,
            (MouseFollowsFocus, Value::Bool(v)) => cfg.focus.mouse_follows_focus = v,
            (KeyTrackerEnabled, Value::Bool(v)) => cfg.key_tracker.enabled = v,
            (KeyTrackerKeys, Value::List(v)) => cfg.key_tracker.keys = v,
            (ActivationPolicy, Value::Text(v)) => {
                use ironland_config::WindowActivationPolicy::*;
                cfg.window_activation.policy = match v.as_str() {
                    "allow" => Allow,
                    "allowlist" => Allowlist,
                    "deny" => Deny,
                    _ => Prompt,
                }
            }
            (ActivationAllowed, Value::List(v)) => cfg.window_activation.allowed = v,

            (StartShell, Value::Bool(v)) => cfg.session.start_shell = v,
            (ShellUnit, Value::Text(v)) => cfg.session.shell_unit = v,
            (RestoreEnabled, Value::Bool(v)) => cfg.session_restore.enabled = v,
            (RestoreVms, Value::Bool(v)) => cfg.session_restore.restore_vms = v,

            (VmUser, Value::Text(v)) => cfg.vm.user = v,
            (VmSshKey, Value::Text(v)) => cfg.vm.ssh_key = non_blank(v),
            (VmPublicKeyFile, Value::Text(v)) => cfg.vm.public_key_file = non_blank(v),
            (VmPublicKey, Value::Text(v)) => cfg.vm.public_key = non_blank(v),
            (VmMemory, Value::Number(Some(n))) => cfg.vm.memory_mb = clamp_u32(n),
            (VmCpus, Value::Number(Some(n))) => cfg.vm.cpus = clamp_u32(n),
            (VmMaxInstances, Value::Number(Some(n))) => cfg.vm.max_instances = clamp_u32(n),
            (VmKvm, Value::Bool(v)) => cfg.vm.kvm = v,

            (DarkMode, Value::Bool(v)) => full.appearance.dark_mode = v,
            (Wallpaper, Value::Text(v)) => cfg.wallpaper = non_blank(v),
            (BlurEnabled, Value::Bool(v)) => cfg.blur.enabled = v,
            (BlurRadius, Value::Number(Some(n))) => cfg.blur.radius = clamp_u32(n),
            (CornersEnabled, Value::Bool(v)) => cfg.corners.enabled = v,
            (CornersRadius, Value::Number(Some(n))) => cfg.corners.radius = clamp_u32(n),
            (GapsInner, Value::Number(Some(n))) => cfg.gaps.inner = clamp_u32(n),
            (GapsOuter, Value::Number(Some(n))) => cfg.gaps.outer = clamp_u32(n),
            (BorderEnabled, Value::Bool(v)) => cfg.border.enabled = v,
            (BorderThickness, Value::Number(Some(n))) => cfg.border.thickness = clamp_u32(n),
            (BorderColor, Value::Text(v)) => cfg.border.color = v,
            (BorderGradient, Value::Text(v)) => cfg.border.gradient_color = non_blank(v),
            (BorderAngle, Value::Float(v)) => cfg.border.angle = v as f32,
            (CursorTheme, Value::Text(v)) => cfg.cursor.theme = non_blank(v),
            (CursorSize, Value::Number(n)) => cfg.cursor.size = n.map(clamp_u32),
            (CursorReturnAfterPen, Value::Bool(v)) => cfg.cursor.return_after_pen = v,
            _ => {}
        }
    }

    /// Whether this field's value differs from the one in `defaults`.
    pub fn differs(self, full: &FullConfig, defaults: &FullConfig) -> bool {
        self.get(full) != self.get(defaults)
    }

    /// The text shown in this field's input for `value`.
    pub fn format(self, value: &Value) -> String {
        match value {
            Value::Text(text) => text.clone(),
            Value::Number(Some(n)) => n.to_string(),
            Value::Number(None) => String::new(),
            Value::Float(f) => format!("{f}"),
            Value::List(items) => items.join(", "),
            Value::Bool(b) => b.to_string(),
        }
    }

    /// Reads what the user typed into this field's input, or says why it
    /// isn't valid.
    pub fn parse(self, input: &str) -> Result<Value, String> {
        let input = input.trim();
        match self.kind() {
            Kind::Text | Kind::OptionalText | Kind::Choice(_) => Ok(Value::Text(input.to_string())),
            Kind::Number { min, max } => {
                parse_number(input, min, max).map(|n| Value::Number(Some(n)))
            }
            Kind::OptionalNumber { min, max } => {
                if input.is_empty() {
                    Ok(Value::Number(None))
                } else {
                    parse_number(input, min, max).map(|n| Value::Number(Some(n)))
                }
            }
            Kind::Float { min, max } => match input.parse::<f64>() {
                Ok(f) if f >= min && f < max => Ok(Value::Float(f)),
                _ => Err(format!(
                    "Enter a number from {min} up to (not including) {max}"
                )),
            },
            Kind::List => Ok(Value::List(split_list(input))),
            Kind::Toggle => Err("not a text field".to_string()),
        }
    }
}

fn parse_number(input: &str, min: u64, max: u64) -> Result<u64, String> {
    match input.parse::<u64>() {
        Ok(n) if (min..=max).contains(&n) => Ok(n),
        _ if max >= u64::from(u32::MAX) => Err(format!("Enter a whole number of at least {min}")),
        _ => Err(format!("Enter a whole number from {min} to {max}")),
    }
}

fn clamp_u32(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn non_blank(text: String) -> Option<String> {
    (!text.trim().is_empty()).then_some(text)
}

/// Splits a comma-separated list, dropping blank entries: `"a, b,,"` is
/// `["a", "b"]`.
pub fn split_list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[Field] = &[
        Field::KeyboardLayout,
        Field::KeyboardVariant,
        Field::KeyboardModel,
        Field::KeyboardOptions,
        Field::CapsLock,
        Field::KeyboardRules,
        Field::Terminal,
        Field::Browser,
        Field::FileManager,
        Field::TopBar,
        Field::LockOnLidClose,
        Field::WorkspaceMode,
        Field::WorkspaceCount,
        Field::WorkspaceDynamic,
        Field::WorkspaceOverlay,
        Field::KeepDisconnected,
        Field::TransitionMs,
        Field::TransitionAxis,
        Field::FollowsMouse,
        Field::MouseFollowsFocus,
        Field::KeyTrackerEnabled,
        Field::KeyTrackerKeys,
        Field::ActivationPolicy,
        Field::ActivationAllowed,
        Field::StartShell,
        Field::ShellUnit,
        Field::RestoreEnabled,
        Field::RestoreVms,
        Field::VmUser,
        Field::VmSshKey,
        Field::VmPublicKeyFile,
        Field::VmPublicKey,
        Field::VmMemory,
        Field::VmCpus,
        Field::VmMaxInstances,
        Field::VmKvm,
        Field::DarkMode,
        Field::Wallpaper,
        Field::BlurEnabled,
        Field::BlurRadius,
        Field::CornersEnabled,
        Field::CornersRadius,
        Field::GapsInner,
        Field::GapsOuter,
        Field::BorderEnabled,
        Field::BorderThickness,
        Field::BorderColor,
        Field::BorderGradient,
        Field::BorderAngle,
        Field::CursorTheme,
        Field::CursorSize,
        Field::CursorReturnAfterPen,
    ];

    /// A value that differs from the default for any field, so `set` can be
    /// seen to land.
    fn other_value(field: Field, current: &Value) -> Value {
        match (field.kind(), current) {
            (Kind::Choice(choices), Value::Text(v)) => Value::Text(
                choices
                    .iter()
                    .find(|c| c.value != v)
                    .unwrap()
                    .value
                    .to_string(),
            ),
            (_, Value::Text(v)) => Value::Text(format!("{v}x")),
            (_, Value::Bool(b)) => Value::Bool(!b),
            (Kind::Number { min, .. }, Value::Number(n)) => {
                Value::Number(Some(n.map_or(min, |n| if n == min { n + 1 } else { min })))
            }
            (_, Value::Number(n)) => Value::Number(Some(n.map_or(7, |n| n + 1))),
            (_, Value::Float(f)) => Value::Float(f + 1.0),
            (_, Value::List(items)) => {
                let mut items = items.clone();
                items.push("Shift_L".into());
                Value::List(items)
            }
        }
    }

    /// Every field reads back what was written to it, and writing one field
    /// touches no other.
    #[test]
    fn each_field_sets_and_gets_only_itself() {
        let defaults = FullConfig::default();
        for &field in ALL {
            let mut full = FullConfig::default();
            let value = other_value(field, &field.get(&full));
            field.set(&mut full, value.clone());
            assert_eq!(field.get(&full), value, "{field:?}");
            assert!(field.differs(&full, &defaults), "{field:?}");
            for &other in ALL.iter().filter(|&&o| o != field) {
                assert!(
                    !other.differs(&full, &defaults),
                    "{field:?} changed {other:?}"
                );
            }
        }
    }

    #[test]
    fn blank_optional_text_means_unset() {
        let mut full = FullConfig::default();
        Field::CursorTheme.set(&mut full, Value::Text("  ".into()));
        assert_eq!(full.config.cursor.theme, None);
        Field::CursorTheme.set(&mut full, Value::Text("Adwaita".into()));
        assert_eq!(full.config.cursor.theme.as_deref(), Some("Adwaita"));
    }

    #[test]
    fn numbers_are_checked_against_their_range() {
        assert_eq!(Field::BlurRadius.parse(" 20 "), Ok(Value::Number(Some(20))));
        assert!(Field::BlurRadius.parse("0").is_err());
        assert!(Field::BlurRadius.parse("51").is_err());
        assert!(Field::VmCpus.parse("0").is_err());
        assert!(Field::VmCpus.parse("two").is_err());
        assert_eq!(Field::GapsOuter.parse("0"), Ok(Value::Number(Some(0))));
        assert_eq!(Field::CursorSize.parse(""), Ok(Value::Number(None)));
        assert!(Field::CursorSize.parse("0").is_err());
        assert_eq!(Field::BorderAngle.parse("45.5"), Ok(Value::Float(45.5)));
        assert!(Field::BorderAngle.parse("360").is_err());
    }

    #[test]
    fn lists_are_split_on_commas() {
        assert_eq!(
            split_list("Control_L, Control_R,, "),
            ["Control_L", "Control_R"]
        );
        assert_eq!(
            Field::KeyTrackerKeys.parse("a,b"),
            Ok(Value::List(vec!["a".into(), "b".into()]))
        );
    }
}

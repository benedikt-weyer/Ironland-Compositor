//! The settings pages and, for the ones made of plain [`Field`]s, their
//! sections and help text.

use crate::fields::Field;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Keyboard,
    Shortcuts,
    Monitors,
    Workspaces,
    Focus,
    Session,
    VirtualMachines,
    Appearance,
}

pub const ALL_PAGES: &[Page] = &[
    Page::Keyboard,
    Page::Shortcuts,
    Page::Monitors,
    Page::Workspaces,
    Page::Focus,
    Page::Session,
    Page::VirtualMachines,
    Page::Appearance,
];

/// A titled group of fields on a page, with help text below it.
pub struct Section {
    pub title: &'static str,
    pub fields: &'static [Field],
    pub hint: &'static str,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Keyboard => "Keyboard & apps",
            Page::Shortcuts => "Shortcuts",
            Page::Monitors => "Monitors",
            Page::Workspaces => "Workspaces",
            Page::Focus => "Focus",
            Page::Session => "Session",
            Page::VirtualMachines => "Virtual machines",
            Page::Appearance => "Appearance",
        }
    }

    /// Lucide icon shown next to the page in the sidebar.
    pub fn icon(self) -> &'static str {
        match self {
            Page::Keyboard => "keyboard",
            Page::Shortcuts => "command",
            Page::Monitors => "monitor",
            Page::Workspaces => "layout-grid",
            Page::Focus => "mouse-pointer",
            Page::Session => "log-in",
            Page::VirtualMachines => "box",
            Page::Appearance => "palette",
        }
    }

    /// The field sections of a page built from [`Field`]s; empty for the
    /// monitors and shortcuts pages, which have their own views.
    pub fn sections(self) -> &'static [Section] {
        match self {
            Page::Keyboard => KEYBOARD,
            Page::Workspaces => WORKSPACES,
            Page::Focus => FOCUS,
            Page::Session => SESSION,
            Page::VirtualMachines => VIRTUAL_MACHINES,
            Page::Appearance => APPEARANCE,
            Page::Shortcuts | Page::Monitors => &[],
        }
    }

    pub fn fields(self) -> impl Iterator<Item = Field> {
        self.sections()
            .iter()
            .flat_map(|section| section.fields.iter().copied())
    }
}

const KEYBOARD: &[Section] = &[
    Section {
        title: "Keyboard layout",
        fields: &[
            Field::KeyboardLayout,
            Field::KeyboardVariant,
            Field::KeyboardModel,
            Field::KeyboardOptions,
            Field::CapsLock,
            Field::KeyboardRules,
        ],
        hint: "These are passed straight to xkbcommon; leave a field empty to use its system default.",
    },
    Section {
        title: "Applications",
        fields: &[Field::Terminal, Field::Browser, Field::FileManager],
        hint: "Commands the \"Open terminal\", \"Open browser\" and \"Open file manager\" shortcuts run.",
    },
    Section {
        title: "Windows and lock",
        fields: &[Field::TopBar, Field::LockOnLidClose],
        hint: "The top bar is the compositor-drawn window header/title bar. It's off by default, so windows get no server-side decoration no matter what they request.",
    },
];

const WORKSPACES: &[Section] = &[Section {
    title: "Virtual desktops",
    fields: &[
        Field::WorkspaceMode,
        Field::WorkspaceCount,
        Field::WorkspaceDynamic,
        Field::WorkspaceOverlay,
        Field::KeepDisconnected,
        Field::TransitionMs,
        Field::TransitionAxis,
    ],
    hint: "Switch workspaces with Super+Left/Right, and move the focused window to an adjacent workspace with Super+Alt+Left/Right (both rebindable on the Shortcuts page). With a dynamic count, navigating or moving a window past the last workspace creates a new one, and empty trailing workspaces are dropped again automatically; otherwise the count above is fixed. With combined workspaces, single monitors can be left out on the Monitors page (\"Own workspaces\"): they stay put when the others switch, and switch on their own. Keeping disconnected monitors hides an unplugged monitor's windows (even the last one's) instead of moving them, and plugging it back into the same connector restores them where they were.",
}];

const FOCUS: &[Section] = &[
    Section {
        title: "Focus",
        fields: &[Field::FollowsMouse, Field::MouseFollowsFocus],
        hint: "\"Focus follows mouse\" focuses whatever window the pointer is over without needing a click (hovering empty space leaves the current focus alone). \"Mouse follows focus\" warps the pointer to the center of a window whenever it's focused some other way: switching workspaces, cycling windows, a newly opened window, or activating a window from the dock.",
    },
    Section {
        title: "Key tracker",
        fields: &[Field::KeyTrackerEnabled, Field::KeyTrackerKeys],
        hint: "Shows whether each listed key is currently pressed (xkb keysym names, comma-separated, e.g. Control_L, Control_R). Useful for finding a stuck key.",
    },
    Section {
        title: "Focusing other programs' windows",
        fields: &[Field::ActivationPolicy, Field::ActivationAllowed],
        hint: "Some programs (e.g. an AI agent dashboard) can bring the window of another process to the front, switching to its workspace. Allowed programs are names (matching the executable's file name) or absolute executable paths, comma-separated. Answers given at the prompt last until the compositor restarts. Programs in a VM or sandbox can never do this.",
    },
];

const SESSION: &[Section] = &[
    Section {
        title: "Starting the shell",
        fields: &[Field::StartShell, Field::ShellUnit],
        hint: "With this on, the compositor runs `systemctl --user start <unit>` as the last step of bringing up the session, after XWayland is ready and DISPLAY/WAYLAND_DISPLAY are exported, so the shell and everything it launches (e.g. Steam) inherit a complete environment. Leave it off if something else already starts your shell. Takes effect the next time the compositor starts.",
    },
    Section {
        title: "Restoring the desktop",
        fields: &[Field::RestoreEnabled, Field::RestoreVms],
        hint: "The compositor keeps the workspaces, the position of every window and how to start its app in ~/.local/state/ironland-compositor/session.json, and starts those apps again at the next login, putting their windows back. Apps that support the xdg-session-management protocol restore their own windows exactly. Throw-away VMs and dialogs are never saved. Takes effect the next time the compositor starts.",
    },
];

const VIRTUAL_MACHINES: &[Section] = &[
    Section {
        title: "Guest login",
        fields: &[
            Field::VmUser,
            Field::VmSshKey,
            Field::VmPublicKeyFile,
            Field::VmPublicKey,
        ],
        hint: "The guest accepts the public key set here. With neither key field set, that is ~/.ssh/id_ed25519.pub plus whatever your ssh-agent holds, and logging in uses the agent.",
    },
    Section {
        title: "Resources",
        fields: &[
            Field::VmMemory,
            Field::VmCpus,
            Field::VmMaxInstances,
            Field::VmKvm,
        ],
        hint: "In the launcher, Left opens the tab of programs that start in a throw-away VM and Right the tab of persistent ones. Each VM runs one program from its own guest image (SSH server, waypipe and just that program): list the programs under [vm.programs] in the config, or on NixOS in services.ironland-compositor.vm.programs, which builds the images for you. Takes effect on the next VM launch.",
    },
];

const APPEARANCE: &[Section] = &[
    Section {
        title: "Colour scheme",
        fields: &[Field::DarkMode],
        hint: "Applies immediately, and is also saved to config.toml so this switch remembers its state. It sets the same GNOME setting that xdg-desktop-portal-gtk exposes as the org.freedesktop.appearance colour scheme, so portal-aware apps pick it up too; it has no effect without xdg-desktop-portal-gtk (or gsettings) installed.",
    },
    Section {
        title: "Wallpaper",
        fields: &[Field::Wallpaper],
        hint: "An image file (PNG/JPEG/WebP) used as the desktop background, scaled and center-cropped to cover each output.",
    },
    Section {
        title: "Blur",
        fields: &[Field::BlurEnabled, Field::BlurRadius],
        hint: "Gaussian blur visible through transparent and translucent parts of application windows. Higher radii are smoother but need more work when the wallpaper changes or an output is resized.",
    },
    Section {
        title: "Rounded corners",
        fields: &[Field::CornersEnabled, Field::CornersRadius],
        hint: "Rounds the corners of window content, in logical pixels, drawn on the GPU.",
    },
    Section {
        title: "Gaps",
        fields: &[Field::GapsInner, Field::GapsOuter],
        hint: "Space, in logical pixels, between tiled windows and between them and the output edges.",
    },
    Section {
        title: "Focus border",
        fields: &[
            Field::BorderEnabled,
            Field::BorderThickness,
            Field::BorderColor,
            Field::BorderGradient,
            Field::BorderAngle,
        ],
        hint: "Draws a border around whichever window has keyboard focus. Leave the gradient colour empty for a solid border, or set it for a two-colour gradient along the gradient angle.",
    },
    Section {
        title: "Cursor",
        fields: &[Field::CursorTheme, Field::CursorSize, Field::CursorReturnAfterPen],
        hint: "Name of an installed Xcursor theme (found under an icons directory's cursors/ subfolder), and the nominal cursor size in pixels. Leaving either empty falls back to the XCURSOR_THEME/XCURSOR_SIZE environment variables, or the compositor's built-in cursor. Changes apply live without reopening windows.",
    },
];

//! Writing settings back into `config.toml` through `toml_edit`, so the
//! user's own comments and layout around them survive.
//!
//! [`write_full`] replaces every setting the editors manage with the values
//! of a complete [`FullConfig`]; tables and keys it doesn't manage (such as
//! `[vm.programs]` or `[performance]`) are left exactly as they were in the
//! file. [`save`] is the whole "Save" of the settings GUI and of
//! `ironlandctl apply`: read the user's file, write the config into it, and
//! replace it atomically.

use std::{
    io,
    path::{Path, PathBuf},
};

use toml_edit::{Array, DocumentMut, Item, Table, value};

use crate::{CapsLockRemap, FullConfig, OutputPosition, Rotation, WorkspaceMode, WorkspaceTransitionAxis};

/// Reads `path` as a [`DocumentMut`], or an empty document if the file
/// doesn't exist yet.
pub fn load_doc(path: &Path) -> Result<DocumentMut, String> {
    match std::fs::read_to_string(path) {
        Ok(contents) => contents
            .parse::<DocumentMut>()
            .map_err(|err| format!("parsing {}: {err}", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(err) => Err(format!("reading {}: {err}", path.display())),
    }
}

/// Atomically writes `contents` to `path`, creating its parent directory if
/// needed, so the compositor's live-reload watcher never sees a partially
/// written file.
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|err| format!("creating {}: {err}", dir.display()))?;

    let unique = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let tmp_path = dir.join(format!(
        ".{}.tmp.{unique}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.toml")
    ));

    std::fs::write(&tmp_path, contents)
        .map_err(|err| format!("writing {}: {err}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp_path);
        format!("replacing {}: {err}", path.display())
    })
}

/// Writes `full` into the config file at `path` (the user's own file unless
/// a caller has reason to pick another), keeping everything in it that
/// [`write_full`] doesn't manage. Returns the path written.
pub fn save_to(path: &Path, full: &FullConfig) -> Result<PathBuf, String> {
    let mut doc = load_doc(path)?;
    write_full(&mut doc, full);
    write_atomic(path, &doc.to_string())?;
    Ok(path.to_path_buf())
}

/// [`save_to`] the user's own config file ([`crate::user_config_path`]),
/// which is where every edit lands, even while `/etc`'s file is the one
/// being read.
pub fn save(full: &FullConfig) -> Result<PathBuf, String> {
    let path = crate::user_config_path().ok_or_else(|| {
        "cannot determine a config path: neither $XDG_CONFIG_HOME nor $HOME is set".to_string()
    })?;
    save_to(&path, full)
}

/// Puts every monitor in `doc` back to automatic placement, refresh rate and
/// rotation (the file's side of [`crate::Config::reset_outputs`]).
pub fn reset_outputs(doc: &mut DocumentMut) {
    let Some(outputs) = doc.get_mut("outputs").and_then(Item::as_table_like_mut) else {
        return;
    };
    for (_, output) in outputs.iter_mut() {
        if let Some(output) = output.as_table_like_mut() {
            for key in ["position", "mirror_of", "refresh_rate", "rotation"] {
                output.remove(key);
            }
        }
    }
}

/// [`reset_outputs`] in the config file currently in effect. If that is the
/// system-wide one, the result is saved as the user's own file instead.
/// Returns the path written, or `None` if there is no config file at all.
pub fn save_reset_outputs() -> Result<Option<PathBuf>, String> {
    let (_, active) = crate::Config::try_load()?;
    let Some(active) = active else {
        return Ok(None);
    };
    let mut doc = load_doc(&active)?;
    reset_outputs(&mut doc);
    let target = if active == Path::new(crate::SYSTEM_CONFIG_PATH) {
        crate::user_config_path().ok_or("neither $XDG_CONFIG_HOME nor $HOME is set")?
    } else {
        active
    };
    write_atomic(&target, &doc.to_string())?;
    Ok(Some(target))
}

pub fn ensure_table<'a>(doc: &'a mut DocumentMut, key: &str) -> &'a mut Table {
    if !doc.contains_key(key) {
        doc.insert(key, Item::Table(Table::new()));
    }
    doc[key]
        .as_table_mut()
        .unwrap_or_else(|| panic!("config.toml has a non-table [{key}]"))
}

/// Sets `key` to `text`, or removes it when `text` is unset or blank (how
/// the compositor reads "use the default").
fn set_optional_str(table: &mut Table, key: &str, text: Option<&str>) {
    match text {
        Some(text) if !text.trim().is_empty() => table[key] = value(text),
        _ => {
            table.remove(key);
        }
    }
}

fn str_array<'a>(items: impl IntoIterator<Item = &'a String>) -> Array {
    items.into_iter().map(String::as_str).collect()
}

fn caps_lock_str(remap: CapsLockRemap) -> &'static str {
    match remap {
        CapsLockRemap::Off => "off",
        CapsLockRemap::Ctrl => "ctrl",
        CapsLockRemap::Level3 => "level3",
    }
}

fn overlay_position_str(position: crate::OverlayPosition) -> &'static str {
    use crate::OverlayPosition::*;
    match position {
        TopLeft => "top_left",
        TopRight => "top_right",
        BottomLeft => "bottom_left",
        BottomRight => "bottom_right",
    }
}

/// The config-file spelling of a [`crate::WindowActivationPolicy`].
pub fn window_activation_policy_str(policy: crate::WindowActivationPolicy) -> &'static str {
    use crate::WindowActivationPolicy::*;
    match policy {
        Allow => "allow",
        Prompt => "prompt",
        Allowlist => "allowlist",
        Deny => "deny",
    }
}

/// Writes every setting the editors manage from `full` into `doc`,
/// replacing whatever was there for those keys.
pub fn write_full(doc: &mut DocumentMut, full: &FullConfig) {
    let cfg = &full.config;

    doc["terminal"] = value(cfg.terminal.as_str());
    doc["browser"] = value(cfg.browser.as_str());
    doc["file_manager"] = value(cfg.file_manager.as_str());
    doc["top_bar"] = value(cfg.top_bar);
    match cfg.wallpaper.as_deref() {
        Some(path) if !path.is_empty() => doc["wallpaper"] = value(path),
        _ => {
            doc.remove("wallpaper");
        }
    }

    let keyboard = ensure_table(doc, "keyboard");
    keyboard["rules"] = value(cfg.keyboard.rules.as_str());
    keyboard["model"] = value(cfg.keyboard.model.as_str());
    keyboard["layout"] = value(cfg.keyboard.layout.as_str());
    keyboard["variant"] = value(cfg.keyboard.variant.as_str());
    keyboard["options"] = value(cfg.keyboard.options.as_str());
    keyboard["caps_lock"] = value(caps_lock_str(cfg.keyboard.caps_lock));

    let blur = ensure_table(doc, "blur");
    blur["enabled"] = value(cfg.blur.enabled);
    blur["radius"] = value(i64::from(cfg.blur.radius));

    let corners = ensure_table(doc, "corners");
    corners["enabled"] = value(cfg.corners.enabled);
    corners["radius"] = value(i64::from(cfg.corners.radius));

    let gaps = ensure_table(doc, "gaps");
    gaps["inner"] = value(i64::from(cfg.gaps.inner));
    gaps["outer"] = value(i64::from(cfg.gaps.outer));

    let border = ensure_table(doc, "border");
    border["enabled"] = value(cfg.border.enabled);
    border["thickness"] = value(i64::from(cfg.border.thickness));
    border["color"] = value(cfg.border.color.as_str());
    set_optional_str(
        border,
        "gradient_color",
        cfg.border.gradient_color.as_deref(),
    );
    border["angle"] = value(f64::from(cfg.border.angle));

    let cursor = ensure_table(doc, "cursor");
    cursor["return_after_pen"] = value(cfg.cursor.return_after_pen);
    set_optional_str(cursor, "theme", cfg.cursor.theme.as_deref());
    match cfg.cursor.size {
        Some(size) if size > 0 => cursor["size"] = value(i64::from(size)),
        _ => {
            cursor.remove("size");
        }
    }

    let focus = ensure_table(doc, "focus");
    focus["follows_mouse"] = value(cfg.focus.follows_mouse);
    focus["mouse_follows_focus"] = value(cfg.focus.mouse_follows_focus);

    let lock = ensure_table(doc, "lock");
    lock["lock_on_lid_close"] = value(cfg.lock.lock_on_lid_close);

    let key_tracker = ensure_table(doc, "key_tracker");
    key_tracker["enabled"] = value(cfg.key_tracker.enabled);
    key_tracker["keys"] = value(str_array(&cfg.key_tracker.keys));
    key_tracker["position"] = value(overlay_position_str(cfg.key_tracker.position));

    let window_activation = ensure_table(doc, "window_activation");
    window_activation["policy"] = value(window_activation_policy_str(cfg.window_activation.policy));
    window_activation["allowed"] = value(str_array(&cfg.window_activation.allowed));

    let appearance = ensure_table(doc, "appearance");
    appearance["dark_mode"] = value(full.appearance.dark_mode);

    let workspaces = ensure_table(doc, "workspaces");
    workspaces["mode"] = value(match cfg.workspaces.mode {
        WorkspaceMode::PerMonitor => "per_monitor",
        WorkspaceMode::Combined => "combined",
    });
    workspaces["count"] = value(cfg.workspaces.count as i64);
    workspaces["dynamic"] = value(cfg.workspaces.dynamic);
    workspaces["overlay"] = value(cfg.workspaces.overlay);
    workspaces["keep_disconnected"] = value(cfg.workspaces.keep_disconnected);
    workspaces["transition_ms"] = value(i64::from(cfg.workspaces.transition_ms));
    workspaces["transition_axis"] = value(match cfg.workspaces.transition_axis {
        WorkspaceTransitionAxis::Horizontal => "horizontal",
        WorkspaceTransitionAxis::Vertical => "vertical",
    });

    let session = ensure_table(doc, "session");
    session["start_shell"] = value(cfg.session.start_shell);
    session["shell_unit"] = value(cfg.session.shell_unit.as_str());

    let restore = ensure_table(doc, "session_restore");
    restore["enabled"] = value(cfg.session_restore.enabled);
    restore["save_delay_ms"] = value(i64::from(cfg.session_restore.save_delay_ms));
    restore["restore_delay_ms"] = value(i64::from(cfg.session_restore.restore_delay_ms));
    restore["claim_timeout_secs"] = value(i64::from(cfg.session_restore.claim_timeout_secs));
    restore["exclude_app_ids"] = value(str_array(&cfg.session_restore.exclude_app_ids));
    restore["restore_vms"] = value(cfg.session_restore.restore_vms);

    let window_animations = ensure_table(doc, "window_animations");
    window_animations["enabled"] = value(cfg.window_animations.enabled);
    window_animations["duration_ms"] = value(i64::from(cfg.window_animations.duration_ms));

    let vm = ensure_table(doc, "vm");
    set_optional_str(vm, "ssh_key", cfg.vm.ssh_key.as_deref());
    set_optional_str(vm, "public_key", cfg.vm.public_key.as_deref());
    set_optional_str(vm, "public_key_file", cfg.vm.public_key_file.as_deref());
    vm["user"] = value(cfg.vm.user.as_str());
    vm["memory_mb"] = value(i64::from(cfg.vm.memory_mb));
    vm["cpus"] = value(i64::from(cfg.vm.cpus));
    vm["kvm"] = value(cfg.vm.kvm);
    vm["max_instances"] = value(i64::from(cfg.vm.max_instances));

    let mut shortcuts = Table::new();
    let mut action_names: Vec<&String> = cfg.shortcuts.keys().collect();
    action_names.sort();
    for name in action_names {
        shortcuts[name.as_str()] = value(str_array(&cfg.shortcuts[name]));
    }
    doc["shortcuts"] = Item::Table(shortcuts);

    let mut gestures = Table::new();
    let mut gesture_actions: Vec<&String> = cfg.gestures.keys().collect();
    gesture_actions.sort();
    for name in gesture_actions {
        gestures[name.as_str()] = value(str_array(&cfg.gestures[name]));
    }
    doc["gestures"] = Item::Table(gestures);

    let mut outputs = Table::new();
    let mut output_names: Vec<&String> = cfg.outputs.keys().collect();
    output_names.sort();
    for name in output_names {
        let settings = &cfg.outputs[name];
        let mut out = Table::new();
        out.set_implicit(false);
        if settings.primary {
            out.insert("primary", value(true));
        }
        if let Some(rate) = settings.refresh_rate {
            out.insert("refresh_rate", value(i64::from(rate)));
        }
        if settings.rotation != Rotation::None {
            out.insert(
                "rotation",
                value(i64::from(settings.rotation.degrees())),
            );
        }
        if settings.detached_workspaces {
            out.insert("detached_workspaces", value(true));
        }
        if let Some(target) = &settings.mirror_of {
            out.insert("mirror_of", value(target.as_str()));
        }
        if let Some(position) = &settings.position {
            let mut pos = Table::new();
            pos.set_implicit(false);
            match position {
                OutputPosition::RightOf { right_of } => {
                    pos.insert("right_of", value(right_of.as_str()));
                }
                OutputPosition::LeftOf { left_of } => {
                    pos.insert("left_of", value(left_of.as_str()));
                }
                OutputPosition::Above { above } => {
                    pos.insert("above", value(above.as_str()));
                }
                OutputPosition::Below { below } => {
                    pos.insert("below", value(below.as_str()));
                }
                OutputPosition::Absolute { x, y } => {
                    pos.insert("x", value(i64::from(*x)));
                    pos.insert("y", value(i64::from(*y)));
                }
            }
            out.insert("position", Item::Table(pos));
        }
        outputs.insert(name.as_str(), Item::Table(out));
    }
    doc["outputs"] = Item::Table(outputs);

    if cfg.input_devices.is_empty() {
        doc.remove("input_devices");
    } else {
        let mut devices = Table::new();
        for (name, settings) in &cfg.input_devices {
            let mut device = Table::new();
            set_optional_str(&mut device, "output", settings.output.as_deref());
            if settings.rotation != Rotation::None {
                device["rotation"] = value(i64::from(settings.rotation.degrees()));
            }
            devices.insert(name, Item::Table(device));
        }
        doc["input_devices"] = Item::Table(devices);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppearanceSettings, CapsLockRemap, Config, InputDeviceSettings, OutputSettings, OverlayPosition};

    /// Parses what [`write_full`] produced the way the compositor would.
    fn read_back(doc: &DocumentMut) -> FullConfig {
        let text = doc.to_string();
        FullConfig {
            config: Config::from_toml(&text).unwrap_or_else(|err| panic!("{err}\n{text}")),
            appearance: AppearanceSettings::from_toml(&text),
        }
    }

    /// Every setting an editor can change must read back unchanged, or a
    /// save would quietly reset it. (This caught `[lock]` and
    /// `[key_tracker]` once being edited in the GUI but never written.)
    #[test]
    fn every_managed_setting_round_trips() {
        let mut full = FullConfig::default();
        let cfg = &mut full.config;
        cfg.keyboard.layout = "de".into();
        cfg.keyboard.variant = "nodeadkeys".into();
        cfg.keyboard.caps_lock = CapsLockRemap::Level3;
        cfg.terminal = "foot".into();
        cfg.browser = "firefox".into();
        cfg.file_manager = "nautilus".into();
        cfg.top_bar = true;
        cfg.wallpaper = Some("/tmp/wall.png".into());
        cfg.blur.enabled = true;
        cfg.blur.radius = 30;
        cfg.corners.enabled = true;
        cfg.corners.radius = 4;
        cfg.gaps.inner = 3;
        cfg.gaps.outer = 9;
        cfg.border.enabled = true;
        cfg.border.thickness = 5;
        cfg.border.color = "#ff0000".into();
        cfg.border.gradient_color = Some("#00ff00".into());
        cfg.border.angle = 90.0;
        cfg.cursor.theme = Some("Adwaita".into());
        cfg.cursor.size = Some(32);
        cfg.cursor.return_after_pen = true;
        cfg.focus.follows_mouse = true;
        cfg.focus.mouse_follows_focus = true;
        cfg.lock.lock_on_lid_close = false;
        cfg.key_tracker.enabled = true;
        cfg.key_tracker.keys = vec!["Shift_L".into()];
        cfg.key_tracker.position = OverlayPosition::BottomRight;
        cfg.window_activation.policy = crate::WindowActivationPolicy::Allowlist;
        cfg.window_activation.allowed = vec!["agent-beacon".into()];
        cfg.workspaces.mode = WorkspaceMode::Combined;
        cfg.workspaces.count = 7;
        cfg.workspaces.dynamic = true;
        cfg.workspaces.overlay = false;
        cfg.workspaces.keep_disconnected = false;
        cfg.workspaces.transition_ms = 0;
        cfg.workspaces.transition_axis = WorkspaceTransitionAxis::Vertical;
        cfg.session.start_shell = true;
        cfg.session.shell_unit = "my-shell.service".into();
        cfg.session_restore.enabled = false;
        cfg.session_restore.save_delay_ms = 750;
        cfg.session_restore.restore_delay_ms = 4000;
        cfg.session_restore.claim_timeout_secs = 20;
        cfg.session_restore.exclude_app_ids = vec!["steam".into(), "Discord".into()];
        cfg.session_restore.restore_vms = false;
        cfg.window_animations.enabled = true;
        cfg.window_animations.duration_ms = 100;
        cfg.vm.user = "guest".into();
        cfg.vm.ssh_key = Some("/home/me/.ssh/vm".into());
        cfg.vm.public_key = Some("ssh-ed25519 AAAA one\nssh-ed25519 BBBB two".into());
        cfg.vm.public_key_file = Some("/home/me/.ssh/vm.pub".into());
        cfg.vm.memory_mb = 4096;
        cfg.vm.cpus = 4;
        cfg.vm.kvm = false;
        cfg.vm.max_instances = 2;
        cfg.shortcuts
            .insert("quit".into(), vec!["ctrl+alt+q".into()]);
        cfg.shortcuts
            .insert("shortcut:dashboard".into(), vec!["super+d".into()]);
        cfg.shortcuts.insert("shortcut:launcher".into(), vec![]);
        cfg.gestures
            .insert("workspace_left".into(), vec!["swipe:4:right".into()]);
        cfg.outputs.insert(
            "eDP-1".into(),
            OutputSettings {
                primary: true,
                refresh_rate: Some(59_940),
                rotation: Rotation::Quarter,
                detached_workspaces: true,
                ..Default::default()
            },
        );
        cfg.outputs.insert(
            "DP-1".into(),
            OutputSettings {
                position: Some(OutputPosition::RightOf {
                    right_of: "eDP-1".into(),
                }),
                ..Default::default()
            },
        );
        cfg.outputs.insert(
            "DP-2".into(),
            OutputSettings {
                position: Some(OutputPosition::Absolute { x: -1920, y: 40 }),
                ..Default::default()
            },
        );
        cfg.outputs.insert(
            "HDMI-A-1".into(),
            OutputSettings {
                mirror_of: Some("eDP-1".into()),
                ..Default::default()
            },
        );
        cfg.input_devices.insert(
            "HUION Huion Tablet_GS1331".into(),
            InputDeviceSettings {
                output: Some("HDMI-A-1".into()),
                rotation: Rotation::Half,
            },
        );
        full.appearance.dark_mode = true;

        let mut doc = DocumentMut::new();
        write_full(&mut doc, &full);
        assert_eq!(read_back(&doc), full);
    }

    #[test]
    fn blank_optional_values_are_removed_not_written_empty() {
        let mut doc: DocumentMut = "[cursor]\ntheme = \"Old\"\nsize = 30\n".parse().unwrap();
        let mut full = FullConfig::default();
        full.config.cursor.theme = Some("  ".into());
        full.config.cursor.size = None;
        write_full(&mut doc, &full);
        let cursor = doc["cursor"].as_table().unwrap();
        assert!(!cursor.contains_key("theme"));
        assert!(!cursor.contains_key("size"));
    }

    /// A user's hand-written comments, and tables no editor manages, survive.
    #[test]
    fn saving_keeps_the_rest_of_the_file() {
        let mut doc: DocumentMut = "# my notes\nterminal = \"foot\"\n\n[session_restore]\n# keep Steam out\nexclude_app_ids = [\"steam\"]\n\n[performance]\nfps_overlay = true\n\n[vm.programs]\nfoot = \"/img/foot.qcow2\"\n"
            .parse()
            .unwrap();
        let mut full = FullConfig::default();
        full.config.session_restore.exclude_app_ids = vec!["steam".into()];
        write_full(&mut doc, &full);
        let text = doc.to_string();
        assert!(text.contains("# my notes"), "{text}");
        assert!(text.contains("# keep Steam out"), "{text}");
        let back = read_back(&doc);
        assert!(back.config.performance.fps_overlay, "{text}");
        assert_eq!(back.config.vm.programs["foot"], "/img/foot.qcow2");
    }

    #[test]
    fn save_to_creates_the_file_and_its_directory() {
        let dir = std::env::temp_dir().join(format!("ironland-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested/config.toml");
        let mut full = FullConfig::default();
        full.config.terminal = "kitty".into();
        assert_eq!(save_to(&path, &full).unwrap(), path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(Config::from_toml(&text).unwrap().terminal, "kitty");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resetting_outputs_keeps_the_primary_and_detached_flags_and_other_settings() {
        let text = r#"
terminal = "foot" # mine

[outputs.DP-2]
primary = true
refresh_rate = 179952
rotation = 90

[outputs.DP-2.position]
x = 1920
y = 0

[outputs.HDMI-A-1]
position = { left_of = "DP-2" }

[outputs.DP-3]
rotation = 180
detached_workspaces = true
"#;
        let mut expected = crate::Config::from_toml(text).unwrap();
        expected.reset_outputs();
        let mut doc: DocumentMut = text.parse().unwrap();
        reset_outputs(&mut doc);

        let config = crate::Config::from_toml(&doc.to_string()).unwrap();
        assert_eq!(config, expected);
        assert_eq!(config.primary_output_name(), Some("DP-2"));
        assert_eq!(config.output_settings("HDMI-A-1"), OutputSettings::default());
        assert_eq!(
            config.output_settings("DP-3"),
            OutputSettings { detached_workspaces: true, ..Default::default() }
        );
        assert!(doc.to_string().contains("# mine"));
    }
}

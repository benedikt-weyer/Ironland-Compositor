use super::*;

impl<BackendData: Backend + 'static> AnvilState<BackendData> {
    /// Reloads and applies the effective config after it changes on disk.
    /// Invalid TOML is deliberately ignored so the currently running setup
    /// remains intact while the user fixes the file.
    pub fn reload_config_if_changed(&mut self) {
        if self.config_last_checked.elapsed() < Duration::from_millis(200) {
            return;
        }
        self.config_last_checked = Instant::now();

        // VM images can appear in /etc (a NixOS switch) without the config
        // file changing.
        self.announce_vm_programs();

        let (new_config, path) = match crate::config::Config::try_load() {
            Ok(loaded) => loaded,
            Err(err) => {
                warn!(%err, "Config reload skipped");
                return;
            }
        };
        if new_config == self.config {
            return;
        }

        self.apply_config(new_config);
        info!(path = ?path, "Applied compositor config without restarting");
    }

    /// Tells the shell which programs can be launched in a VM, if that
    /// changed.
    fn announce_vm_programs(&mut self) {
        self.vm_launch_state
            .update_programs(self.config.vm.all_programs().into_keys().collect());
    }

    pub(super) fn apply_config(&mut self, new_config: crate::config::Config) {
        self.request_redraw();
        let old_config = self.config.clone();

        if new_config.keyboard != old_config.keyboard {
            let keyboard_settings = new_config.keyboard.clone();
            if let Some(keyboard) = self.seat.get_keyboard()
                && let Err(err) = keyboard.set_xkb_config(self, crate::keybindings::to_xkb_config(&keyboard_settings))
            {
                warn!(
                    ?err,
                    "Failed to apply keyboard config; keeping the previous keymap"
                );
            }
        }

        self.keybindings = crate::input_handler::compile_keybindings(&new_config);
        self.super_tap_action = crate::input_handler::compile_super_tap_action(&new_config);
        self.super_tap_pending = None;
        self.gesture_bindings = crate::input_handler::compile_gesture_bindings(&new_config);
        self.gesture_tracker = None;

        if new_config.wallpaper != old_config.wallpaper {
            self.wallpaper = crate::wallpaper::Wallpaper::load(new_config.wallpaper.as_deref());
        }

        if new_config.key_tracker != old_config.key_tracker {
            self.key_tracker = crate::key_tracker::KeyTracker::new(&new_config.key_tracker);
        }

        let top_bar_changed = new_config.top_bar != old_config.top_bar;
        self.config = new_config;
        self.announce_vm_programs();

        if top_bar_changed {
            use xdg_decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode;
            // The negotiated modes don't depend on `top_bar`, only whether
            // server-side decorated windows get a header bar.
            for window in crate::shell::workspace::all_windows(self) {
                #[allow(irrefutable_let_patterns)]
                if let Some(toplevel) = window.0.toplevel() {
                    let is_ssd =
                        toplevel.with_pending_state(|state| state.decoration_mode == Some(Mode::ServerSide));
                    window.set_ssd(self.config.top_bar && is_ssd);
                }
                #[cfg(feature = "xwayland")]
                if let Some(xsurface) = window.0.x11_surface() {
                    window.set_ssd(self.config.top_bar && !xsurface.is_decorated());
                }
            }
        }

        if self.config.workspaces != old_config.workspaces {
            crate::shell::workspace::apply_config(self);
        }
        crate::shell::workspace::rejoin_groups(self, &old_config);
        if self.config.outputs != old_config.outputs {
            BackendData::apply_output_config(self, &old_config);
            self.relayout_outputs();
        }
        if self.config.cursor != old_config.cursor {
            BackendData::apply_cursor_config(self);
        }
        crate::ext_workspace::ext_workspace_sync(self);
    }

    /// Places every output where the config wants it and refits everything
    /// that depends on their position and shape: panels, windows and running
    /// screen captures. Call it after an output was connected, disconnected,
    /// turned or scaled, or its settings changed.
    pub(crate) fn relayout_outputs(&mut self) {
        self.apply_output_positions();
        for output in self.space.outputs() {
            smithay::desktop::layer_map_for_output(output).arrange();
        }
        crate::shell::fixup_windows(&mut self.space, self.pointer.current_location());
        crate::shell::tiling::retile_all_outputs(self);
        for session in &self.screencopy.sessions {
            if let Some(constraints) = crate::screencopy::source_constraints(&session.source()) {
                session.update_constraints(constraints);
            }
        }
    }

    fn apply_output_positions(&mut self) {
        let outputs: Vec<(Output, Rectangle<i32, Logical>)> = self
            .space
            .outputs()
            .map(|output| (output.clone(), self.space.output_geometry(output).unwrap_or_default()))
            .collect();
        let sizes: Vec<(String, Size<i32, Logical>)> = outputs
            .iter()
            .map(|(output, geometry)| (output.name(), geometry.size))
            .collect();
        let layout =
            crate::keybindings::resolve_output_layout(&sizes, |name| self.config.output_settings(name));

        let pointer_location = self.pointer.current_location();
        let pointer_output = self.space.output_under(pointer_location).next().cloned();
        for (output, old) in &outputs {
            let Some((_, new)) = layout.iter().find(|(name, _)| *name == output.name()) else {
                continue;
            };
            self.space.map_output(output, new.loc);
            // The space's location is internal; this is the one clients see.
            if output.current_location() != new.loc {
                output.change_current_state(None, None, None, Some(new.loc));
            }
            let delta = new.loc - old.loc;
            if delta != Point::default() {
                crate::shell::workspace::shift_windows(self, output, delta);
                if pointer_output.as_ref() == Some(output) {
                    self.pointer.set_location(pointer_location + delta.to_f64());
                }
            }
        }

        // The primary output goes first in the space's order.
        if let Some(primary) = self.config.primary_output_name()
            && let Some(first) = outputs.iter().position(|(output, _)| output.name() == primary)
            && first != 0
        {
            let mut ordered: Vec<(Output, Point<i32, Logical>)> = outputs
                .iter()
                .map(|(output, _)| (output.clone(), self.space.output_geometry(output).unwrap().loc))
                .collect();
            ordered[..=first].rotate_right(1);
            for (output, _) in &ordered {
                self.space.unmap_output(output);
            }
            for (output, location) in &ordered {
                self.space.map_output(output, *location);
            }
        }
        self.space.refresh();
    }
}

#[cfg(feature = "udev")]
impl AnvilState<crate::udev::UdevData> {
    /// Puts every monitor back to automatic placement, refresh rate, rotation
    /// and scale, in the config file too: the way out when a setting left the
    /// screens unusable.
    pub(crate) fn reset_outputs(&mut self) {
        match ironland_config::edit::save_reset_outputs() {
            Ok(path) => info!(?path, "Reset every monitor to automatic"),
            Err(err) => warn!(%err, "Reset every monitor, but couldn't save it"),
        }
        let mut config = self.config.clone();
        config.reset_outputs();
        self.apply_config(config);

        // Undo the live-only changes of the scale and rotate shortcuts.
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in &outputs {
            output.change_current_state(
                None,
                Some(smithay::utils::Transform::Normal),
                Some(smithay::output::Scale::Integer(1)),
                None,
            );
        }
        self.relayout_outputs();
        for output in &outputs {
            self.backend_data.reset_buffers(output);
        }
    }
}

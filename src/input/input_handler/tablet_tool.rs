use super::*;
#[cfg(feature = "udev")]
use smithay::reexports::wayland_server::Resource;

/// The cursor while a pen, which drags it along, is in range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PenCursor {
    /// Where it was before.
    origin: Point<f64, Logical>,
    /// Where the pen last put it.
    pen: Point<f64, Logical>,
}

impl PenCursor {
    /// Where the cursor, now at `current`, goes once the pen is gone: back if
    /// `return_after_pen`, else where the pen left it at `pen`. It stays put
    /// if something else (the mouse) moved it since the pen last did.
    fn leave(
        self,
        current: Point<f64, Logical>,
        pen: Point<f64, Logical>,
        return_after_pen: bool,
    ) -> Point<f64, Logical> {
        if current != self.pen {
            current
        } else if return_after_pen {
            self.origin
        } else {
            pen
        }
    }
}

/// The mouse button a pen's own button (a `BTN_*` code) stands for in an app
/// without pen support.
fn mouse_button(pen_button: u32) -> Option<u32> {
    const BTN_STYLUS: u32 = 0x14b;
    const BTN_STYLUS2: u32 = 0x14c;
    match pen_button {
        BTN_STYLUS => Some(BTN_RIGHT),
        BTN_STYLUS2 => Some(BTN_MIDDLE),
        // A tablet's mouse tool.
        BTN_LEFT | BTN_RIGHT | BTN_MIDDLE => Some(pen_button),
        _ => None,
    }
}

#[cfg(feature = "udev")]
impl AnvilState<UdevData> {
    /// Whether what is under the pen only understands a mouse: a client that
    /// didn't bind the tablet protocol, or the compositor's own overlays.
    fn pen_acts_as_mouse(&self, tool: &tablet::tool::TabletToolHandle<Self>) -> bool {
        if self.permission_prompt.is_visible()
            || self.permission_prompt.chooser_visible()
            || self.overview.is_visible()
            || self.vm_overview.is_visible()
        {
            return true;
        }
        match self.pointer.current_focus() {
            // Header bars take the pen's events themselves.
            Some(PointerFocusTarget::SSD(_)) => false,
            Some(focus) => focus
                .wl_surface()
                .and_then(|surface| surface.client())
                .is_none_or(|client| tool.client_tools(&client).next().is_none()),
            None => true,
        }
    }

    /// Presses or releases `button` for the pen if it has to act as a mouse
    /// here. Returns whether it did; otherwise the tablet event is to be sent.
    fn press_pen_mouse_button(
        &mut self,
        tool: &tablet::tool::TabletToolHandle<Self>,
        button: Option<u32>,
        pressed: bool,
        time: InputTime,
    ) -> bool {
        if pressed {
            if !self.pen_acts_as_mouse(tool) {
                return false;
            }
            if let Some(button) = button
                && !self.pen_mouse_buttons.contains(&button)
            {
                self.pen_mouse_buttons.push(button);
                self.press_pointer_button(button, wl_pointer::ButtonState::Pressed, time);
            }
            return true;
        }
        // A release goes wherever its press went.
        let Some(held) = self.pen_mouse_buttons.iter().position(|b| Some(*b) == button) else {
            return false;
        };
        let button = self.pen_mouse_buttons.remove(held);
        self.press_pointer_button(button, wl_pointer::ButtonState::Released, time);
        true
    }

    pub(super) fn on_tablet_tool_axis<B: InputBackend>(&mut self, evt: B::TabletToolAxisEvent) {
        let tablet_seat = self.seat.tablet_seat();

        if let Some(pointer_location) = self.touch_location_transformed(&evt) {
            let pointer = self.pointer.clone();
            let under = self.surface_under(pointer_location);
            let tool = tablet_seat.get_tool(&evt.tool());
            let time = InputTime::now();

            if let Some(cursor) = &mut self.pen_cursor {
                cursor.pen = pointer_location;
            }
            pointer.motion(
                self,
                under.clone(),
                &MotionEvent {
                    location: pointer_location,
                    serial: SCOUNTER.next_serial(),
                    time,
                },
            );

            if let Some(tool) = tool {
                let frame = tablet::tool::AxisFrame {
                    pressure: evt.pressure_has_changed().then(|| evt.pressure()),
                    distance: evt.distance_has_changed().then(|| evt.distance()),
                    tilt: evt
                        .tilt_has_changed()
                        .then(|| self.tilt_transformed(&evt.device().id(), evt.tilt())),
                    rotation: evt.rotation_has_changed().then(|| evt.rotation()),
                    slider: evt.slider_has_changed().then(|| evt.slider_position()),
                    wheel: evt
                        .wheel_has_changed()
                        .then(|| (evt.wheel_delta(), evt.wheel_delta_discrete())),
                };

                tool.axis(self, frame);

                tool.motion(
                    self,
                    under,
                    &tablet::tool::MotionEvent {
                        location: pointer_location,
                        serial: SCOUNTER.next_serial(),
                        time,
                    },
                );

                tool.frame(self, time);
            }

            pointer.frame(self);
        }
    }

    pub(super) fn on_tablet_tool_proximity<B: InputBackend>(
        &mut self,
        dh: &DisplayHandle,
        evt: B::TabletToolProximityEvent,
    ) {
        let tablet_seat = self.seat.tablet_seat();

        if let Some(pointer_location) = self.touch_location_transformed(&evt) {
            let tool = evt.tool();

            let pointer = self.pointer.clone();
            let under = self.surface_under(pointer_location);
            let tablet = tablet_seat.get_tablet(&TabletDescriptor::from(&evt.device()));
            let tool = tablet_seat
                .get_tool(&tool)
                .unwrap_or_else(|| tablet_seat.add_wp_tool(self, dh, &tool));

            // Normally released by now, but not if the screen was locked.
            for button in std::mem::take(&mut self.pen_mouse_buttons) {
                self.press_pointer_button(button, wl_pointer::ButtonState::Released, evt.time());
            }

            let cursor_location = pointer.current_location();
            let new_cursor_location = match evt.state() {
                ProximityState::In => {
                    self.pen_cursor = Some(PenCursor {
                        origin: cursor_location,
                        pen: pointer_location,
                    });
                    pointer_location
                }
                ProximityState::Out => {
                    let return_after_pen = self.config.cursor.return_after_pen;
                    self.pen_cursor.take().map_or(pointer_location, |cursor| {
                        // The monitors may have changed in the meantime.
                        self.clamp_coords(cursor.leave(cursor_location, pointer_location, return_after_pen))
                    })
                }
            };

            let cursor_under = self.surface_under(new_cursor_location);
            pointer.motion(
                self,
                cursor_under,
                &MotionEvent {
                    location: new_cursor_location,
                    serial: SCOUNTER.next_serial(),
                    time: evt.time(),
                },
            );
            pointer.frame(self);

            if let Some(tablet) = tablet {
                let frame = tablet::tool::AxisFrame {
                    pressure: evt.pressure_has_changed().then(|| evt.pressure()),
                    distance: evt.distance_has_changed().then(|| evt.distance()),
                    tilt: evt
                        .tilt_has_changed()
                        .then(|| self.tilt_transformed(&evt.device().id(), evt.tilt())),
                    rotation: evt.rotation_has_changed().then(|| evt.rotation()),
                    slider: evt.slider_has_changed().then(|| evt.slider_position()),
                    wheel: evt
                        .wheel_has_changed()
                        .then(|| (evt.wheel_delta(), evt.wheel_delta_discrete())),
                };

                match evt.state() {
                    ProximityState::In => {
                        tool.proximity_in(
                            self,
                            under,
                            tablet,
                            &tablet::tool::ProximityInEvent {
                                location: pointer_location,
                                axis: Some(frame),
                                serial: SCOUNTER.next_serial(),
                                time: evt.time(),
                            },
                        );
                    }
                    ProximityState::Out => {
                        tool.proximity_out(
                            self,
                            &tablet::tool::ProximityOutEvent {
                                serial: SCOUNTER.next_serial(),
                                time: evt.time(),
                            },
                        );
                    }
                }

                // Doing this in an idle handler would allow other events (e.g. buttons) to be
                // sent as part of the same frame, which is closer to what the protocol
                // expect, and let well behaved clients accumulate events.
                tool.frame(self, evt.time());
            }
        }
    }

    pub(super) fn on_tablet_tool_tip<B: InputBackend>(&mut self, evt: B::TabletToolTipEvent) {
        let tool = self.seat.tablet_seat().get_tool(&evt.tool());

        if let Some(tool) = tool {
            let pressed = evt.tip_state() == TabletToolTipState::Down;
            if self.press_pen_mouse_button(&tool, Some(BTN_LEFT), pressed, evt.time()) {
                return;
            }

            let serial = SCOUNTER.next_serial();

            match evt.tip_state() {
                TabletToolTipState::Down => {
                    tool.down(
                        self,
                        &tablet::tool::DownEvent {
                            serial,
                            time: evt.time(),
                        },
                    );

                    // change the keyboard focus
                    self.update_keyboard_focus(self.pointer.current_location(), serial);
                }
                TabletToolTipState::Up => {
                    tool.up(
                        self,
                        &tablet::tool::UpEvent {
                            serial,
                            time: evt.time(),
                        },
                    );
                }
            }

            tool.frame(self, evt.time());
        }
    }

    pub(super) fn on_tablet_button<B: InputBackend>(&mut self, evt: B::TabletToolButtonEvent) {
        let tool = self.seat.tablet_seat().get_tool(&evt.tool());

        if let Some(tool) = tool {
            let pressed = evt.button_state() == input::ButtonState::Pressed;
            if self.press_pen_mouse_button(&tool, mouse_button(evt.button()), pressed, evt.time()) {
                return;
            }

            tool.button(
                self,
                &tablet::tool::ButtonEvent {
                    serial: SCOUNTER.next_serial(),
                    button: evt.button(),
                    state: evt.button_state(),
                    time: evt.time(),
                },
            );

            tool.frame(self, evt.time());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PenCursor;

    #[test]
    fn cursor_returns_unless_the_mouse_moved_it_after_the_pen() {
        let cursor = PenCursor {
            origin: (100.0, 200.0).into(),
            pen: (3000.0, 500.0).into(),
        };
        let left_at = (3001.0, 500.0).into();
        assert_eq!(cursor.leave(cursor.pen, left_at, true), cursor.origin);
        assert_eq!(cursor.leave(cursor.pen, left_at, false), left_at);
        let mouse = (50.0, 60.0).into();
        assert_eq!(cursor.leave(mouse, left_at, true), mouse);
        assert_eq!(cursor.leave(mouse, left_at, false), mouse);
    }
}

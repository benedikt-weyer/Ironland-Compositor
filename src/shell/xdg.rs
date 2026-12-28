use std::cell::RefCell;

use smithay::{
    desktop::{
        PopupKeyboardGrab, PopupKind, PopupPointerGrab, PopupUngrabStrategy, Space, Window,
        WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
        space::SpaceElement,
    },
    input::{
        Seat,
        pointer::{Focus, GrabStartData as PointerGrabStartData},
    },
    output::Output,
    reexports::{
        wayland_protocols::xdg::{decoration as xdg_decoration, shell::server::xdg_toplevel},
        wayland_server::{
            Resource,
            protocol::{wl_output, wl_seat, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Rectangle, Serial},
    wayland::{
        compositor::{self, with_states},
        seat::WaylandFocus,
        shell::xdg::{
            Configure, PopupSurface, PositionerState, ToplevelCachedState, ToplevelSurface, XdgShellHandler,
            XdgShellState, XdgToplevelSurfaceData,
        },
    },
};
use tracing::{trace, warn};

use crate::{
    focus::KeyboardFocusTarget,
    shell::{TiledTouchResizeGrab, TouchMoveSurfaceGrab, TouchResizeSurfaceGrab},
    state::{AnvilState, Backend},
};

use super::{
    FullscreenSurface, PointerMoveSurfaceGrab, PointerResizeSurfaceGrab, ResizeData, ResizeEdge, ResizeState,
    SurfaceData, TiledResizeGrab, WindowElement, fullscreen_output_geometry, place_new_window, tiling,
};

impl<BackendData: Backend> XdgShellHandler for AnvilState<BackendData> {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Do not send a configure here, the initial configure
        // of a xdg_surface has to be sent during the commit if
        // the surface is not already configured

        // A client may destroy its xdg_toplevel/xdg_surface and immediately
        // create new ones on the same wl_surface (e.g. some toolkits do this
        // on a display-mode change) instead of destroying the wl_surface
        // itself. Smithay's XdgToplevelSurfaceData is lazily created once per
        // wl_surface and never reset on role-object destruction, so the new
        // toplevel would otherwise inherit `initial_configure_sent = true`
        // from the previous one's lifetime and never get a configure sent -
        // the client then waits forever and never attaches a buffer.
        with_states(surface.wl_surface(), |states| {
            if let Some(attrs) = states.data_map.get::<XdgToplevelSurfaceData>() {
                attrs.lock().unwrap().initial_configure_sent = false;
            }
        });

        let window = WindowElement(Window::new_wayland_window(surface.clone()));
        if tiling::should_tile(&window) {
            tiling::tile_new_window(self, &window, self.pointer.current_location());
        } else if let Some(output) = place_new_window(&mut self.space, self.pointer.current_location(), &window, true)
        {
            super::workspace::assign_new_window(&window, &output, true);
        }

        compositor::add_post_commit_hook(surface.wl_surface(), |state: &mut Self, _, surface| {
            handle_toplevel_commit(&mut state.space, surface);
            tiling::resync_committed_window(state, surface);
        });

        // Part of a session being restored? (By process; the app id comes later.)
        self.session_window_created(&window);

        crate::foreign_toplevel::sync(self);
    }

    fn toplevel_destroyed(&mut self, _surface: ToplevelSurface) {
        crate::foreign_toplevel::sync(self);
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.any_window_for_surface(surface.wl_surface()) {
            self.session_window_identified(&window);
        }
        crate::foreign_toplevel::sync(self);
    }

    fn title_changed(&mut self, _surface: ToplevelSurface) {
        crate::foreign_toplevel::sync(self);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        // Do not send a configure here, the initial configure
        // of a xdg_surface has to be sent during the commit if
        // the surface is not already configured

        self.unconstrain_popup(&surface);

        if let Err(err) = self.popups.track_popup(PopupKind::from(surface)) {
            warn!("Failed to track popup: {}", err);
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let seat: Seat<AnvilState<BackendData>> = Seat::from_resource(&seat).unwrap();
        self.move_request_xdg(&surface, &seat, serial)
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: wl_seat::WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let seat: Seat<AnvilState<BackendData>> = Seat::from_resource(&seat).unwrap();

        if let Some(touch) = seat.get_touch()
            && touch.has_grab(serial) {
                let start_data = touch.grab_start_data().unwrap();
                tracing::info!(?start_data);

                // If the client disconnects after requesting a move
                // we can just ignore the request
                let Some(window) = self.window_for_surface(surface.wl_surface()) else {
                    tracing::info!("no window");
                    return;
                };

                // If the focus was for a different surface, ignore the request.
                if start_data.focus.is_none()
                    || !start_data
                        .focus
                        .as_ref()
                        .unwrap()
                        .0
                        .same_client_as(&surface.wl_surface().id())
                {
                    tracing::info!("different surface");
                    return;
                }

                // A tiled window is resized in place - its dragged edge
                // pushes the tiling tree's border rather than pulling the
                // window out into floating.
                if let Some((output, workspace_idx)) = tiling::locate(self, &window) {
                    let grab = TiledTouchResizeGrab {
                        start_data,
                        window,
                        edges: edges.into(),
                        output,
                        workspace_idx,
                    };
                    touch.set_grab(self, grab, serial);
                    return;
                }

                let geometry = window.geometry();
                let loc = self.space.element_location(&window).unwrap();
                let (initial_window_location, initial_window_size) = (loc, geometry.size);

                with_states(surface.wl_surface(), move |states| {
                    states
                        .data_map
                        .get::<RefCell<SurfaceData>>()
                        .unwrap()
                        .borrow_mut()
                        .resize_state = ResizeState::Resizing(ResizeData {
                        edges: edges.into(),
                        initial_window_location,
                        initial_window_size,
                    });
                });

                let grab = TouchResizeSurfaceGrab {
                    start_data,
                    window,
                    edges: edges.into(),
                    initial_window_location,
                    initial_window_size,
                    last_window_size: initial_window_size,
                };

                touch.set_grab(self, grab, serial);
                return;
            }

        let pointer = seat.get_pointer().unwrap();

        // Check that this surface has a click grab.
        if !pointer.has_grab(serial) {
            return;
        }

        let start_data = pointer.grab_start_data().unwrap();

        let window = self.window_for_surface(surface.wl_surface()).unwrap();

        // If the focus was for a different surface, ignore the request.
        if start_data.focus.is_none()
            || !start_data
                .focus
                .as_ref()
                .unwrap()
                .0
                .same_client_as(&surface.wl_surface().id())
        {
            return;
        }

        // A tiled window is resized in place - its dragged edge pushes the
        // tiling tree's border rather than pulling the window out into
        // floating.
        if let Some((output, workspace_idx)) = tiling::locate(self, &window) {
            let grab = TiledResizeGrab {
                start_data,
                window,
                edges: edges.into(),
                output,
                workspace_idx,
            };
            pointer.set_grab(self, grab, serial, Focus::Clear);
            return;
        }

        let geometry = window.geometry();
        let loc = self.space.element_location(&window).unwrap();
        let (initial_window_location, initial_window_size) = (loc, geometry.size);

        with_states(surface.wl_surface(), move |states| {
            states
                .data_map
                .get::<RefCell<SurfaceData>>()
                .unwrap()
                .borrow_mut()
                .resize_state = ResizeState::Resizing(ResizeData {
                edges: edges.into(),
                initial_window_location,
                initial_window_size,
            });
        });

        let grab = PointerResizeSurfaceGrab {
            start_data,
            window,
            edges: edges.into(),
            initial_window_location,
            initial_window_size,
            last_window_size: initial_window_size,
        };

        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    fn ack_configure(&mut self, surface: WlSurface, configure: Configure) {
        if let Configure::Toplevel(configure) = configure {
            if let Some(serial) = with_states(&surface, |states| {
                if let Some(data) = states.data_map.get::<RefCell<SurfaceData>>()
                    && let ResizeState::WaitingForFinalAck(_, serial) = data.borrow().resize_state {
                        return Some(serial);
                    }

                None
            }) {
                // When the resize grab is released the surface
                // resize state will be set to WaitingForFinalAck
                // and the client will receive a configure request
                // without the resize state to inform the client
                // resizing has finished. Here we will wait for
                // the client to acknowledge the end of the
                // resizing. To check if the surface was resizing
                // before sending the configure we need to use
                // the current state as the received acknowledge
                // will no longer have the resize state set
                let is_resizing = with_states(&surface, |states| {
                    states
                        .cached_state
                        .get::<ToplevelCachedState>()
                        .current()
                        .last_acked
                        .as_ref()
                        .is_some_and(|c| c.state.states.contains(xdg_toplevel::State::Resizing))
                });

                if configure.serial >= serial && is_resizing {
                    with_states(&surface, |states| {
                        let mut data = states
                            .data_map
                            .get::<RefCell<SurfaceData>>()
                            .unwrap()
                            .borrow_mut();
                        if let ResizeState::WaitingForFinalAck(resize_data, _) = data.resize_state {
                            data.resize_state = ResizeState::WaitingForCommit(resize_data);
                        } else {
                            unreachable!()
                        }
                    });
                }
            }

            let window = self
                .space
                .elements()
                .find(|element| element.wl_surface().as_deref() == Some(&surface));
            if let Some(window) = window {
                use xdg_decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode;
                let is_ssd = configure
                    .state
                    .decoration_mode
                    .map(|mode| mode == Mode::ServerSide)
                    .unwrap_or(false);
                // `top_bar` is the user's global switch for the header bar;
                // without it a server-side decorated window has no decoration.
                window.set_ssd(is_ssd && self.config.top_bar);
            }
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, mut wl_output: Option<wl_output::WlOutput>) {
        // NOTE: This is only one part of the solution. We can set the
        // location and configure size here, but the surface should be rendered fullscreen
        // independently from its buffer size
        let wl_surface = surface.wl_surface();

        let output_geometry = fullscreen_output_geometry(wl_surface, wl_output.as_ref(), &mut self.space);

        if let Some((output, geometry)) = output_geometry {
            let client = match self.display_handle.get_client(wl_surface.id()) {
                Ok(client) => client,
                Err(_) => return,
            };
            for output in output.client_outputs(&client) {
                wl_output = Some(output);
            }
            let window = self
                .space
                .elements()
                .find(|window| window.wl_surface().map(|s| &*s == wl_surface).unwrap_or(false))
                .unwrap();

            surface.with_pending_state(|state| {
                state.states.set(xdg_toplevel::State::Fullscreen);
                state.size = Some(geometry.size);
                // `bounds` is a leftover from this window's initial
                // placement (see `place_new_window`), where it's set to the
                // *non-exclusive* zone - i.e. the output minus whatever
                // space the shell's bar/dock/border reserve. Left as-is, a
                // client that treats `bounds` as a hard cap even while
                // fullscreen (rather than deferring to `size`) ends up
                // rendering short of the screen's bottom/right edge by
                // exactly that reserved amount. Fullscreen covers the whole
                // output, so the bound needs to match.
                state.bounds = Some(geometry.size);
                state.fullscreen_output = wl_output;
            });
            output.user_data().insert_if_missing(FullscreenSurface::default);
            output
                .user_data()
                .get::<FullscreenSurface>()
                .unwrap()
                .set(window.clone());
            trace!("Fullscreening: {:?}", window);
            // Move a tiled window to the output's origin (see
            // `tiling::apply_layout_impl`), so its fullscreen-sized buffer
            // doesn't overhang onto a neighbouring output.
            if tiling::locate(self, window).is_some_and(|(o, _)| o == output) {
                tiling::apply_layout(self, &output);
            }
            crate::foreign_toplevel::sync(self);
        }

        // The protocol demands us to always reply with a configure,
        // regardless of we fulfilled the request or not
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        } else {
            // Will be sent during initial configure
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        let ret = surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Fullscreen);
            state.size = None;
            state.fullscreen_output.take()
        });
        // The output this window is the fullscreen surface of, looked up by
        // the window itself (like `shell::x11::unfullscreen_request` does)
        // rather than only by the `fullscreen_output` recorded at
        // `fullscreen_request`: a window re-fullscreened by
        // `workspace::restore_fullscreen` may not carry a matching one, and
        // then the output stayed fullscreen - no bar, no layers - after the
        // client had already left fullscreen.
        let window = self.window_for_surface(surface.wl_surface());
        let mut laid_out = false;
        let output = window
            .as_ref()
            .and_then(|window| {
                self.space
                    .outputs()
                    .find(|o| {
                        o.user_data()
                            .get::<FullscreenSurface>()
                            .and_then(|f| f.get())
                            .as_ref()
                            == Some(window)
                    })
                    .cloned()
            })
            .or_else(|| ret.as_ref().and_then(Output::from_resource));
        if let Some(output) = output {
            // Restore `bounds` to the non-exclusive zone (matching
            // `place_new_window`'s initial value) now that the window no
            // longer covers the whole output.
            let bounds = layer_map_for_output(&output).non_exclusive_zone().size;
            surface.with_pending_state(|state| {
                state.bounds = Some(bounds);
            });
            if let Some(fullscreen) = output.user_data().get::<FullscreenSurface>()
                && fullscreen.get().is_some_and(|w| Some(&w) == window.as_ref())
            {
                trace!("Unfullscreening: {:?}", fullscreen.get());
                fullscreen.clear();
                self.backend_data.reset_buffers(&output);
                // Give a tiled window its tile back (size and position)
                // instead of leaving the size to the client, which keeps the
                // whole-output size it had while fullscreen.
                if let Some(window) = &window
                    && tiling::locate(self, window).is_some_and(|(o, _)| o == output)
                {
                    tiling::apply_layout(self, &output);
                    laid_out = true;
                }
                crate::foreign_toplevel::sync(self);
            }
        }

        // The protocol demands us to always reply with a configure,
        // regardless of we fulfilled the request or not (`apply_layout`
        // above sends one when it resized the window).
        if surface.is_initial_configure_sent() {
            if laid_out {
                surface.send_pending_configure();
            } else {
                surface.send_configure();
            }
        } else {
            // Will be sent during initial configure
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        // NOTE: This should use layer-shell when it is implemented to
        // get the correct maximum size
        let window = self.window_for_surface(surface.wl_surface()).unwrap();
        let outputs_for_window = self.space.outputs_for_element(&window);
        let output = outputs_for_window
            .first()
            // The window hasn't been mapped yet, use the primary output instead
            .or_else(|| self.space.outputs().next())
            // Assumes that at least one output exists
            .expect("No outputs found");
        let geometry = self.space.output_geometry(output).unwrap();

        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Maximized);
            state.size = Some(geometry.size);
        });
        self.space.map_element(window, geometry.loc, true);

        // The protocol demands us to always reply with a configure,
        // regardless of we fulfilled the request or not
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        } else {
            // Will be sent during initial configure
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Maximized);
            state.size = None;
        });

        // The protocol demands us to always reply with a configure,
        // regardless of we fulfilled the request or not
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        } else {
            // Will be sent during initial configure
        }
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        let seat: Seat<AnvilState<BackendData>> = Seat::from_resource(&seat).unwrap();
        let kind = PopupKind::Xdg(surface);
        if let Some(root) = find_popup_root_surface(&kind).ok().and_then(|root| {
            self.space
                .elements()
                .find(|w| w.wl_surface().map(|s| *s == root).unwrap_or(false))
                .cloned()
                .map(KeyboardFocusTarget::from)
                .or_else(|| {
                    self.space
                        .outputs()
                        .find_map(|o| {
                            let map = layer_map_for_output(o);
                            map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL).cloned()
                        })
                        .map(KeyboardFocusTarget::LayerSurface)
                })
        }) {
            let ret = self.popups.grab_popup(root, kind, &seat, serial);

            if let Ok(mut grab) = ret {
                if let Some(keyboard) = seat.get_keyboard() {
                    if keyboard.is_grabbed()
                        && !(keyboard.has_grab(serial)
                            || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
                    {
                        grab.ungrab(PopupUngrabStrategy::All);
                        return;
                    }
                    keyboard.set_focus(self, grab.current_grab(), serial);
                    keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
                }
                if let Some(pointer) = seat.get_pointer() {
                    if pointer.is_grabbed()
                        && !(pointer.has_grab(serial)
                            || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
                    {
                        grab.ungrab(PopupUngrabStrategy::All);
                        return;
                    }
                    pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
                }
            }
        }
    }
}

impl<BackendData: Backend> AnvilState<BackendData> {
    pub fn move_request_xdg(&mut self, surface: &ToplevelSurface, seat: &Seat<Self>, serial: Serial) {
        if let Some(touch) = seat.get_touch()
            && touch.has_grab(serial) {
                let start_data = touch.grab_start_data().unwrap();

                // If the client disconnects after requesting a move
                // we can just ignore the request
                let Some(window) = self.window_for_surface(surface.wl_surface()) else {
                    return;
                };

                // If the focus was for a different surface, ignore the request.
                if start_data.focus.is_none()
                    || !start_data
                        .focus
                        .as_ref()
                        .unwrap()
                        .0
                        .same_client_as(&surface.wl_surface().id())
                {
                    return;
                }

                // Dragging a tiled window pulls it out of the tree for the
                // duration of the drag; `was_tiled` has the grab snap it
                // back into the tiling grid on drop instead of leaving it
                // floating (see `TouchMoveSurfaceGrab::unset`).
                let was_tiled = tiling::untile_window(self, &window);

                let mut initial_window_location = self.space.element_location(&window).unwrap();

                // If surface is maximized then unmaximize it
                let changed = surface.with_pending_state(|state| {
                    if state.states.unset(xdg_toplevel::State::Maximized) {
                        state.size = None;
                        true
                    } else {
                        false
                    }
                });
                if changed {
                    surface.send_configure();

                    // NOTE: In real compositor mouse location should be mapped to a new window size
                    // For example, you could:
                    // 1) transform mouse pointer position from compositor space to window space (location relative)
                    // 2) divide the x coordinate by width of the window to get the percentage
                    //   - 0.0 would be on the far left of the window
                    //   - 0.5 would be in middle of the window
                    //   - 1.0 would be on the far right of the window
                    // 3) multiply the percentage by new window width
                    // 4) by doing that, drag will look a lot more natural
                    //
                    // but for anvil needs setting location to pointer location is fine
                    initial_window_location = start_data.location.to_i32_round();
                }

                let grab = TouchMoveSurfaceGrab {
                    last_location: start_data.location,
                    start_data,
                    window,
                    initial_window_location,
                    was_tiled,
                };

                touch.set_grab(self, grab, serial);
                return;
            }

        let pointer = seat.get_pointer().unwrap();

        // Check that this surface has a click grab.
        if !pointer.has_grab(serial) {
            return;
        }

        let start_data = pointer.grab_start_data().unwrap();

        // If the client disconnects after requesting a move
        // we can just ignore the request
        let Some(window) = self.window_for_surface(surface.wl_surface()) else {
            return;
        };

        // If the focus was for a different surface, ignore the request.
        if start_data.focus.is_none()
            || !start_data
                .focus
                .as_ref()
                .unwrap()
                .0
                .same_client_as(&surface.wl_surface().id())
        {
            return;
        }

        // Dragging a tiled window pulls it out of the tree for the duration
        // of the drag; `was_tiled` has the grab snap it back into the tiling
        // grid on drop instead of leaving it floating (see
        // `PointerMoveSurfaceGrab::unset`).
        let was_tiled = tiling::untile_window(self, &window);

        let mut initial_window_location = self.space.element_location(&window).unwrap();

        // If surface is maximized then unmaximize it
        let changed = surface.with_pending_state(|state| {
            if state.states.unset(xdg_toplevel::State::Maximized) {
                state.size = None;
                true
            } else {
                false
            }
        });
        if changed {
            surface.send_configure();

            // NOTE: In real compositor mouse location should be mapped to a new window size
            // For example, you could:
            // 1) transform mouse pointer position from compositor space to window space (location relative)
            // 2) divide the x coordinate by width of the window to get the percentage
            //   - 0.0 would be on the far left of the window
            //   - 0.5 would be in middle of the window
            //   - 1.0 would be on the far right of the window
            // 3) multiply the percentage by new window width
            // 4) by doing that, drag will look a lot more natural
            //
            // but for anvil needs setting location to pointer location is fine
            let pos = pointer.current_location();
            initial_window_location = (pos.x as i32, pos.y as i32).into();
        }

        let grab = PointerMoveSurfaceGrab {
            last_location: start_data.location,
            start_data,
            window,
            initial_window_location,
            was_tiled,
        };

        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    /// Starts a move grab directly from a Super+left-drag, i.e. without a
    /// client having requested it via `xdg_toplevel::move` (or the X11
    /// equivalent). Mirrors [`Self::move_request_xdg`] but the window comes
    /// from hit-testing the pointer location rather than a serial-matched
    /// client request, since the compositor itself is initiating the drag.
    /// Returns `false` (leaving the button press to be handled normally) if
    /// there's no window under the pointer to drag.
    pub fn start_super_move_grab(&mut self, serial: Serial, button: u32) -> bool {
        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();

        let Some(window) = self.space.element_under(location).map(|(w, _)| w.clone()) else {
            return false;
        };

        let focus = self.surface_under(location);

        let was_tiled = tiling::untile_window(self, &window);
        let mut initial_window_location = self.space.element_location(&window).unwrap();

        // If surface is maximized then unmaximize it, same as
        // `move_request_xdg` - dragging it should un-maximize like any other
        // move.
        if let Some(toplevel) = window.0.toplevel() {
            let changed = toplevel.with_pending_state(|state| {
                if state.states.unset(xdg_toplevel::State::Maximized) {
                    state.size = None;
                    true
                } else {
                    false
                }
            });
            if changed {
                toplevel.send_configure();
                initial_window_location = (location.x as i32, location.y as i32).into();
            }
        }

        crate::shell::workspace::raise_window(&mut self.space, &window);
        #[cfg(feature = "xwayland")]
        if let Some(surface) = window.0.x11_surface() {
            self.xwm.as_mut().unwrap().raise_window(surface).unwrap();
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, Some(window.clone().into()), serial);
        }

        let start_data = PointerGrabStartData {
            focus,
            button,
            location,
        };

        let grab = PointerMoveSurfaceGrab {
            last_location: location,
            start_data,
            window,
            initial_window_location,
            was_tiled,
        };

        pointer.set_grab(self, grab, serial, Focus::Clear);
        true
    }

    /// Moves `popup` onto the screen as far as its positioner allows.
    pub(super) fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self.window_for_surface(&root) else {
            self.unconstrain_layer_popup(popup, &root);
            return;
        };

        let mut outputs_for_window = self.space.outputs_for_element(&window);
        if outputs_for_window.is_empty() {
            return;
        }

        // Get a union of all outputs' geometries.
        let mut outputs_geo = self
            .space
            .output_geometry(&outputs_for_window.pop().unwrap())
            .unwrap();
        for output in outputs_for_window {
            outputs_geo = outputs_geo.merge(self.space.output_geometry(&output).unwrap());
        }

        let window_geo = self.space.element_geometry(&window).unwrap();

        // The target geometry for the positioner should be relative to its parent's geometry, so
        // we will compute that here.
        let mut target = outputs_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }

    /// [`Self::unconstrain_popup`] for a popup of the layer surface `root`
    /// (e.g. the shell's dock), which stays on that surface's output.
    fn unconstrain_layer_popup(&self, popup: &PopupSurface, root: &WlSurface) {
        let Some(mut target) = self.space.outputs().find_map(|output| {
            let map = layer_map_for_output(output);
            let layer = map.layer_for_surface(root, WindowSurfaceType::TOPLEVEL)?;
            // Relative to the output, like the layer's own geometry.
            let mut target = Rectangle::from_size(self.space.output_geometry(output)?.size);
            target.loc -= map.layer_geometry(layer)?.loc;
            Some(target)
        }) else {
            return;
        };
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

/// Should be called on `WlSurface::commit` of xdg toplevel
fn handle_toplevel_commit(space: &mut Space<WindowElement>, surface: &WlSurface) -> Option<()> {
    let window = space
        .elements()
        .find(|w| w.wl_surface().as_deref() == Some(surface))
        .cloned()?;

    let mut window_loc = space.element_location(&window)?;
    let geometry = window.geometry();

    let new_loc: Point<Option<i32>, Logical> = with_states(window.wl_surface().as_deref()?, |states| {
        let data = states.data_map.get::<RefCell<SurfaceData>>()?.borrow_mut();

        if let ResizeState::Resizing(resize_data) = data.resize_state {
            let edges = resize_data.edges;
            let loc = resize_data.initial_window_location;
            let size = resize_data.initial_window_size;

            // If the window is being resized by top or left, its location must be adjusted
            // accordingly.
            edges.intersects(ResizeEdge::TOP_LEFT).then(|| {
                let new_x = edges
                    .intersects(ResizeEdge::LEFT)
                    .then_some(loc.x + (size.w - geometry.size.w));

                let new_y = edges
                    .intersects(ResizeEdge::TOP)
                    .then_some(loc.y + (size.h - geometry.size.h));

                (new_x, new_y).into()
            })
        } else {
            None
        }
    })?;

    if let Some(new_x) = new_loc.x {
        window_loc.x = new_x;
    }
    if let Some(new_y) = new_loc.y {
        window_loc.y = new_y;
    }

    if new_loc.x.is_some() || new_loc.y.is_some() {
        // If TOP or LEFT side of the window got resized, we have to move it
        space.map_element(window, window_loc, false);
    }

    Some(())
}

//! Virtual desktops ("workspaces"), layered on top of [`super::tiling`].
//!
//! Each output keeps its own set of workspaces - a workspace is just a
//! workspace-indexed slot: tiled windows live in [`super::tiling::TilingState`]
//! (already indexed by workspace), and floating windows are tracked here in
//! a small per-workspace registry, since unlike tiled windows their position
//! isn't recomputable from a layout tree and has to be remembered across a
//! hide/show cycle.
//!
//! Two things sit on top of that per-output storage:
//!
//! - **Mode** ([`crate::config::WorkspaceMode`]): in `PerMonitor` mode,
//!   switching workspaces only touches the output the switch was requested
//!   on. In `Combined` mode, every output is switched to the same index at
//!   once, so all monitors always show "workspace N" together (GNOME-style) -
//!   except the ones with `detached_workspaces` set, which behave as in
//!   `PerMonitor` mode (see [`switch_group`]).
//!   Moving a window to an adjacent workspace always targets the window's
//!   own output in both modes - workspaces don't relocate windows across
//!   monitors, only across slots on their own.
//! - **Dynamic growth**: if enabled, navigating or moving a window past the
//!   last workspace creates a new one on demand, and trailing empty
//!   workspaces are pruned back down again automatically (GNOME-style).
//!   Otherwise the workspace count is fixed.

use std::cell::{Cell, RefCell, RefMut};
use std::time::{Duration, Instant};

use smithay::{
    desktop::{Space, space::SpaceElement},
    output::Output,
    reexports::{wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::Resource},
    utils::{IsAlive, Logical, Point, Rectangle, SERIAL_COUNTER, Size},
    wayland::{pointer_constraints::with_pointer_constraint, seat::WaylandFocus},
};

use crate::{
    config::{Config, WorkspaceMode, WorkspaceTransitionAxis},
    state::{AnvilState, Backend},
};

use super::{FullscreenSurface, WindowElement, tiling};

/// How long the workspace-dot overlay stays on screen after a switch.
pub const OVERLAY_DURATION_MS: u64 = 1200;

/// Per-window bookkeeping: which output + workspace a window is currently
/// homed to, and (floating windows only) the location to restore it to when
/// that workspace becomes visible again.
#[derive(Default)]
struct WindowHome {
    output: RefCell<Option<Output>>,
    index: RefCell<usize>,
    floating_pos: RefCell<Option<Point<i32, Logical>>>,
    /// Whether this window was the output's fullscreen surface at the last
    /// time its workspace was hidden - restored by [`show_workspace`].
    fullscreen: RefCell<bool>,
    /// When this window last received keyboard focus, `None` if it never
    /// did. [`focus_most_recent`] goes by it.
    focused_at: Cell<Option<Instant>>,
}

impl WindowHome {
    fn get(window: &WindowElement) -> &WindowHome {
        window.user_data().insert_if_missing(WindowHome::default);
        window.user_data().get::<WindowHome>().unwrap()
    }
}

/// Per-output workspace bookkeeping: which workspace is active, how many
/// exist, and the floating windows homed to each one.
#[derive(Default)]
pub struct WorkspaceState {
    active: RefCell<usize>,
    count: RefCell<usize>,
    floating: RefCell<Vec<Vec<WindowElement>>>,
}

impl WorkspaceState {
    pub fn get(output: &Output) -> &WorkspaceState {
        output
            .user_data()
            .insert_if_missing(WorkspaceState::default);
        let state = output.user_data().get::<WorkspaceState>().unwrap();
        // Lazily-created state (e.g. touched before `init_output` runs)
        // still needs at least one workspace to be usable.
        if *state.count.borrow() == 0 {
            *state.count.borrow_mut() = 1;
        }
        state
    }

    pub fn active(&self) -> usize {
        *self.active.borrow()
    }

    pub fn count(&self) -> usize {
        *self.count.borrow()
    }

    fn floating_slot(&self, idx: usize) -> RefMut<'_, Vec<WindowElement>> {
        let mut floating = self.floating.borrow_mut();
        if floating.len() <= idx {
            floating.resize_with(idx + 1, Vec::new);
        }
        RefMut::map(floating, |v| &mut v[idx])
    }

    fn floating_at(&self, idx: usize) -> Vec<WindowElement> {
        self.floating.borrow().get(idx).cloned().unwrap_or_default()
    }
}

/// Whether `output` switches workspaces together with the other monitors:
/// `Combined` mode, and it isn't detached from it.
fn is_combined(config: &Config, output: &Output) -> bool {
    config.workspaces.mode == WorkspaceMode::Combined
        && !config
            .outputs
            .get(&output.name())
            .is_some_and(|settings| settings.detached_workspaces)
}

/// The outputs that switch workspaces when `output` does: every combined one
/// if it is one of them, else just itself.
fn switch_group(config: &Config, space: &Space<WindowElement>, output: &Output) -> Vec<Output> {
    if !is_combined(config, output) {
        return vec![output.clone()];
    }
    space.outputs().filter(|o| is_combined(config, o)).cloned().collect()
}

/// Another output that `output` has to show the same workspace as, if any.
fn group_peer<'a>(config: &Config, space: &'a Space<WindowElement>, output: &Output) -> Option<&'a Output> {
    if !is_combined(config, output) {
        return None;
    }
    space.outputs().find(|o| *o != output && is_combined(config, o))
}

/// Sets up workspace state for a newly connected output: how many
/// workspaces it starts with, and, if it switches together with others (see
/// [`switch_group`]), syncing its active index/count to whatever those are
/// already showing so a hot-plugged monitor joins the same virtual desktop.
///
/// Takes `config`/`space` rather than `&AnvilState` so it can be called from
/// backend code that's already holding a disjoint mutable borrow of another
/// `AnvilState` field (e.g. a backend device entry) at the call site.
pub fn init_output(config: &Config, space: &Space<WindowElement>, output: &Output) {
    let settings = &config.workspaces;
    // In dynamic mode workspaces are meant to grow on demand and prune back
    // down to a minimum of one when empty (see `prune_trailing_empty`), so a
    // freshly connected output starts at that floor rather than at
    // `settings.count` - otherwise, since pruning only runs on a workspace
    // switch, it would sit stuck showing `count` empty workspaces (e.g. in
    // molunga-shell's workspace indicator) until the user first navigated
    // away and back.
    let initial_count = if settings.dynamic { 1 } else { settings.count.max(1) };
    let (active, count) = group_peer(config, space, output)
        .map(|o| {
            let other = WorkspaceState::get(o);
            (other.active(), other.count())
        })
        .unwrap_or((0, initial_count));
    let ws = WorkspaceState::get(output);
    *ws.active.borrow_mut() = active;
    *ws.count.borrow_mut() = count;
}

/// Where a parked output sat in the space when its monitor was unplugged,
/// so its floating windows can follow it if it comes back somewhere else.
struct ParkedAt(RefCell<Point<i32, Logical>>);

/// Moves `output`'s windows by `delta`, after the output itself moved that
/// far: the visible ones, and where hidden floating ones will reappear.
pub(crate) fn shift_windows<B: Backend>(
    state: &mut AnvilState<B>,
    output: &Output,
    delta: Point<i32, Logical>,
) {
    let visible: Vec<(WindowElement, Point<i32, Logical>)> = state
        .space
        .elements()
        .filter(|window| window_home(window).is_some_and(|(home, _)| home == *output))
        .filter_map(|window| Some((window.clone(), state.space.element_location(window)?)))
        .collect();
    for (window, location) in visible {
        state.space.relocate_element(&window, location + delta);
    }
    for window in WorkspaceState::get(output).floating.borrow().iter().flatten() {
        if let Some(position) = WindowHome::get(window).floating_pos.borrow_mut().as_mut() {
            *position += delta;
        }
    }
}

/// Keeps `output`'s workspaces and windows alive after its monitor is
/// unplugged (`workspaces.keep_disconnected`): its active workspace's windows
/// are hidden exactly as if the user had switched away (floating positions
/// and fullscreen state remembered), and the output - which owns the
/// per-output workspace and tiling state - is parked in
/// [`AnvilState::parked_outputs`] instead of being dropped. Windows stay
/// homed to it. [`restore_output`] undoes this.
///
/// Call this while `output` is still mapped in the space, before unmapping it.
pub(crate) fn park_output<B: Backend>(state: &mut AnvilState<B>, output: &Output) {
    finalize_transition(state, output);

    if let Some(geo) = state.space.output_geometry(output) {
        output
            .user_data()
            .insert_if_missing(|| ParkedAt(RefCell::new(geo.loc)));
        *output.user_data().get::<ParkedAt>().unwrap().0.borrow_mut() = geo.loc;
    }

    let idx = WorkspaceState::get(output).active();
    hide_workspace(state, output, idx);

    if !state.parked_outputs.contains(output) {
        state.parked_outputs.push(output.clone());
    }

    // Keyboard focus must not stay on a window that was just hidden.
    let focus_was_here = tiling::current_focused_window(state)
        .and_then(|w| window_home(&w))
        .is_some_and(|(home, _)| home == *output);
    if focus_was_here {
        let other = state.space.outputs().find(|o| *o != output).cloned();
        match other {
            Some(other) => {
                focus_most_recent(state, &[other]);
            }
            None => {
                if let Some(keyboard) = state.seat.get_keyboard() {
                    keyboard.set_focus(state, None, SERIAL_COUNTER.next_serial());
                }
            }
        }
    }
}

/// Brings a previously [parked](park_output) output back: its floating
/// windows are shifted to follow it if it was placed somewhere else this
/// time (and pulled back on-screen if its new monitor is smaller), and its
/// active workspace is shown again - tiled windows reflowed into the new
/// geometry, floating ones put back where they were.
///
/// `output` must already be mapped in the space and removed from
/// [`AnvilState::parked_outputs`].
pub(crate) fn restore_output<B: Backend>(state: &mut AnvilState<B>, output: &Output) {
    let Some(geo) = state.space.output_geometry(output) else {
        return;
    };
    let ws = WorkspaceState::get(output);

    // Combined monitors show the same workspace, so a returning one rejoins
    // whatever the others are on now.
    if let Some(other) = group_peer(&state.config, &state.space, output) {
        let other = WorkspaceState::get(other);
        let (active, count) = (other.active(), other.count());
        *ws.active.borrow_mut() = active;
        let merged = ws.count().max(count);
        *ws.count.borrow_mut() = merged;
    }

    let delta = output
        .user_data()
        .get::<ParkedAt>()
        .map(|at| geo.loc - *at.0.borrow())
        .unwrap_or_default();
    for window in ws.floating.borrow().iter().flatten() {
        if let Some(pos) = WindowHome::get(window).floating_pos.borrow_mut().as_mut() {
            let moved = *pos + delta;
            *pos = if geo.contains(moved) {
                moved
            } else {
                Point::from((
                    moved
                        .x
                        .clamp(geo.loc.x + 32, (geo.loc.x + geo.size.w - 64).max(geo.loc.x + 32)),
                    moved
                        .y
                        .clamp(geo.loc.y + 32, (geo.loc.y + geo.size.h - 64).max(geo.loc.y + 32)),
                ))
            };
        }
    }

    // Windows that were opened while no monitor was connected never got a
    // home (there was no output to assign them to); adopt them now, but only
    // when this is the first monitor back so ordinary hotplugs don't touch
    // windows other code is mid-way through placing.
    if state.space.outputs().count() == 1 {
        let unhomed: Vec<WindowElement> = state
            .space
            .elements()
            .filter(|w| window_home(w).is_none())
            .cloned()
            .collect();
        for window in unhomed {
            assign_new_window(&window, output, true);
        }
    }

    let idx = ws.active();
    show_workspace(state, output, idx);

    if tiling::current_focused_window(state).is_none() {
        focus_most_recent(state, std::slice::from_ref(output));
    }
}

/// Applies changed workspace settings to every connected output. When a
/// fixed count shrinks, windows from removed slots are preserved by moving
/// them into the new last workspace before the public workspace list is
/// updated.
pub fn apply_config<B: Backend>(state: &mut AnvilState<B>) {
    let outputs: Vec<Output> = state.space.outputs().cloned().collect();
    let count = state.config.workspaces.count.max(1);

    for output in &outputs {
        let old_count = WorkspaceState::get(output)
            .count()
            .max(tiling::TilingState::len(output));
        let destination = count - 1;
        let area = tiling::tiling_area(&state.space, output, state.config.gaps.outer as i32);

        for idx in count..old_count {
            let tiled = tiling::TilingState::tree(output, idx).windows();
            for window in tiled {
                tiling::TilingState::tree_mut(output, idx).remove(&window);
                tiling::TilingState::tree_mut(output, destination).insert(
                    window.clone(),
                    area,
                    None,
                );
                *WindowHome::get(&window).index.borrow_mut() = destination;
            }

            let floating = WorkspaceState::get(output).floating_at(idx);
            WorkspaceState::get(output).floating_slot(idx).clear();
            for window in floating {
                *WindowHome::get(&window).index.borrow_mut() = destination;
                let mut destination_slot = WorkspaceState::get(output).floating_slot(destination);
                if !destination_slot.contains(&window) {
                    destination_slot.push(window);
                }
            }
        }
        *WorkspaceState::get(output).count.borrow_mut() = count;
    }

    let combined_active = outputs
        .iter()
        .find(|output| is_combined(&state.config, output))
        .map(|output| WorkspaceState::get(output).active().min(count - 1))
        .unwrap_or(0);
    let mut switched = Vec::new();
    for output in &outputs {
        let target = if is_combined(&state.config, output) {
            combined_active
        } else {
            WorkspaceState::get(output).active().min(count - 1)
        };
        if set_active(state, output, target) {
            switched.push(output.clone());
        }
        // `set_active` returns early if the index was already right; make
        // sure a reduced destination workspace is reflowed either way.
        tiling::apply_layout(state, output);
    }
    refocus_if_hidden(state, &switched);
}

/// After monitors were attached to the combined switching again (their
/// `detached_workspaces` was turned off), brings each of them to the
/// workspace the rest of the group is on. A newly detached one just stays
/// where it is.
pub(crate) fn rejoin_groups<B: Backend>(state: &mut AnvilState<B>, old_config: &Config) {
    let (joined, group): (Vec<Output>, Vec<Output>) = state
        .space
        .outputs()
        .filter(|output| is_combined(&state.config, output))
        .cloned()
        .partition(|output| !is_combined(old_config, output));
    let Some(leader) = group.first().or(joined.first()) else {
        return;
    };
    let active = WorkspaceState::get(leader).active();

    let switched: Vec<Output> = joined
        .into_iter()
        .filter(|output| set_active(state, output, active))
        .collect();
    refocus_if_hidden(state, &switched);
}

/// After a settings change switched the workspaces of `switched`: moves the
/// keyboard focus there, but only if the focused window got hidden by it. A
/// settings change shouldn't take the focus from a window that is still there.
fn refocus_if_hidden<B: Backend>(state: &mut AnvilState<B>, switched: &[Output]) {
    if switched.is_empty() {
        return;
    }
    let still_visible = tiling::current_focused_window(state)
        .and_then(|window| window_home(&window))
        .is_some_and(|(output, idx)| WorkspaceState::get(&output).active() == idx);
    if !still_visible {
        focus_most_recent(state, switched);
    }
}

/// Registers a newly mapped window (tiled or floating) as belonging to
/// `output`'s currently active workspace.
pub fn assign_new_window(window: &WindowElement, output: &Output, floating: bool) {
    let idx = WorkspaceState::get(output).active();
    let home = WindowHome::get(window);
    *home.output.borrow_mut() = Some(output.clone());
    *home.index.borrow_mut() = idx;
    if floating {
        let mut slot = WorkspaceState::get(output).floating_slot(idx);
        if !slot.contains(window) {
            slot.push(window.clone());
        }
    }
}

/// Records that `window` just became floating, having been pulled out of
/// `output`'s workspace `idx` tiling tree. Tracks its current on-screen
/// position (if mapped) so it reappears there next time that workspace is shown.
pub fn mark_floating<B: Backend>(
    state: &AnvilState<B>,
    window: &WindowElement,
    output: &Output,
    idx: usize,
) {
    let home = WindowHome::get(window);
    *home.output.borrow_mut() = Some(output.clone());
    *home.index.borrow_mut() = idx;
    {
        let mut slot = WorkspaceState::get(output).floating_slot(idx);
        if !slot.contains(window) {
            slot.push(window.clone());
        }
    }
    if let Some(loc) = state.space.element_location(window) {
        *home.floating_pos.borrow_mut() = Some(loc);
    }
}

/// Removes `window`'s registration from whichever floating slot [`mark_floating`]
/// last put it in, without otherwise touching its tiled/floating status -
/// used when a tiling drag-and-drop re-tiles a window that briefly went
/// through [`mark_floating`] when the drag grab started.
pub(crate) fn unregister_floating(window: &WindowElement) {
    let home = WindowHome::get(window);
    if let Some(output) = home.output.borrow().clone() {
        let idx = *home.index.borrow();
        WorkspaceState::get(&output).floating_slot(idx).retain(|w| w != window);
    }
}

/// Drops dead windows from every output's floating registry. Tiled windows
/// are cleaned up by [`tiling::cleanup_dead`] (which calls this too).
/// Returns whether any window was removed.
pub fn cleanup_dead<B: Backend>(state: &AnvilState<B>) -> bool {
    let mut changed = false;
    for output in state.all_outputs() {
        let ws = WorkspaceState::get(output);
        for slot in ws.floating.borrow_mut().iter_mut() {
            let old_len = slot.len();
            slot.retain(|w| w.alive());
            changed |= slot.len() != old_len;
        }
    }
    changed
}

/// The next workspace index `delta` steps from `cur`, or `None` if that step
/// is out of bounds (below zero, or past the last workspace in fixed mode).
fn target_index(cur: usize, count: usize, delta: i32, dynamic: bool) -> Option<usize> {
    let next = cur as i32 + delta;
    if next < 0 {
        return None;
    }
    let next = next as usize;
    if !dynamic && next >= count {
        return None;
    }
    Some(next)
}

fn show_overlay<B: Backend>(state: &mut AnvilState<B>) {
    if state.config.workspaces.overlay {
        state.workspace_overlay_shown = Some(Instant::now());
    }
}

/// Unmaps every window (tiled or floating) belonging to `output`'s
/// workspace `idx`, remembering floating windows' positions first.
///
/// If one of them is `output`'s current fullscreen surface, that's also
/// cleared here - otherwise `render::output_elements` (which checks
/// `FullscreenSurface` before anything else) would keep drawing the now
/// unmapped window's last frame over whatever workspace replaces it.
/// [`show_workspace`] restores it if the window is still shown again later.
fn hide_workspace<B: Backend>(state: &mut AnvilState<B>, output: &Output, idx: usize) {
    let current_fullscreen = output
        .user_data()
        .get::<FullscreenSurface>()
        .and_then(|f| f.get());
    let mut unfullscreened = false;

    let tiled = tiling::TilingState::tree(output, idx).windows();
    for window in &tiled {
        if window.alive() {
            unfullscreened |= hide_window(state, output, window, current_fullscreen.as_ref());
        }
    }

    let floating = WorkspaceState::get(output).floating_at(idx);
    for window in &floating {
        if !window.alive() {
            continue;
        }
        if let Some(loc) = state.space.element_location(window) {
            *WindowHome::get(window).floating_pos.borrow_mut() = Some(loc);
        }
        unfullscreened |= hide_window(state, output, window, current_fullscreen.as_ref());
    }

    if unfullscreened {
        state.backend_data.reset_buffers(output);
        crate::foreign_toplevel::sync(state);
        crate::ext_workspace::ext_workspace_sync(state);
        crate::workspace_windows::sync(state);
    }
}

/// Unmaps a single window, recording (and clearing) whether it was
/// `output`'s fullscreen surface. Returns whether it was.
fn hide_window<B: Backend>(
    state: &mut AnvilState<B>,
    output: &Output,
    window: &WindowElement,
    current_fullscreen: Option<&WindowElement>,
) -> bool {
    state.space.unmap_elem(window);

    let was_fullscreen = current_fullscreen == Some(window);
    *WindowHome::get(window).fullscreen.borrow_mut() = was_fullscreen;
    if was_fullscreen
        && let Some(fullscreen) = output.user_data().get::<FullscreenSurface>()
    {
        fullscreen.clear();
    }
    was_fullscreen
}

/// Maps `output`'s workspace `idx` floating windows back into the space at
/// their remembered positions (first dropping any that died while hidden).
/// Returns them, for callers that need the full window list alongside the
/// tiled ones.
fn map_floating<B: Backend>(state: &mut AnvilState<B>, output: &Output, idx: usize) -> Vec<WindowElement> {
    let ws = WorkspaceState::get(output);
    if let Some(slot) = ws.floating.borrow_mut().get_mut(idx) {
        slot.retain(|w| w.alive());
    }
    let floating = ws.floating_at(idx);
    for window in &floating {
        let pos = WindowHome::get(window)
            .floating_pos
            .borrow()
            .unwrap_or_default();
        state.space.map_element(window.clone(), pos, false);
    }
    floating
}

/// Maps every (alive) window belonging to `output`'s workspace `idx` back
/// into the space: tiled windows are reflowed, floating ones restored to
/// their last known position. Whichever of them (if any) was fullscreen when
/// [`hide_workspace`] hid this workspace becomes `output`'s fullscreen
/// surface again.
fn show_workspace<B: Backend>(state: &mut AnvilState<B>, output: &Output, idx: usize) {
    let fullscreen = tiling::TilingState::tree(output, idx)
        .windows()
        .into_iter()
        .chain(WorkspaceState::get(output).floating_at(idx))
        .find(|w| w.alive() && *WindowHome::get(w).fullscreen.borrow());

    // The fullscreen window must be the output's fullscreen surface again
    // *before* the tree is laid out (same as `shell::x11` does on map):
    // otherwise `apply_layout` first configures it to its tile, with the
    // fullscreen state still set, and `restore_fullscreen` right after to
    // the whole output. Firefox reads that pair as a compositor-driven
    // fullscreen and stays in its own F11 mode when the video leaves
    // fullscreen.
    if let Some(window) = &fullscreen {
        output.user_data().insert_if_missing(FullscreenSurface::default);
        output.user_data().get::<FullscreenSurface>().unwrap().set(window.clone());
    }

    // `apply_layout` reflows `output`'s *active* workspace, which by the
    // time this runs is already `idx` (the caller updates `active` first).
    tiling::apply_layout(state, output);
    map_floating(state, output, idx);

    if let Some(window) = fullscreen {
        restore_fullscreen(state, output, &window);
    }
}

/// Re-fullscreens `window` on `output` after its workspace becomes visible
/// again, undoing what [`hide_workspace`] did when it was hidden.
fn restore_fullscreen<B: Backend>(state: &mut AnvilState<B>, output: &Output, window: &WindowElement) {
    let Some(geometry) = state.space.output_geometry(output) else {
        return;
    };

    #[allow(irrefutable_let_patterns)]
    if let Some(toplevel) = window.0.toplevel() {
        toplevel.with_pending_state(|s| {
            s.states.set(xdg_toplevel::State::Fullscreen);
            s.size = Some(geometry.size);
            // See the comment on the same assignment in
            // `shell::xdg::fullscreen_request` - without this a client that
            // treats `bounds` as a hard cap leaves a margin at the
            // bottom/right, sized to whatever the shell reserves there.
            s.bounds = Some(geometry.size);
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
        }
    }
    #[cfg(feature = "xwayland")]
    if let Some(x11) = window.0.x11_surface() {
        let _ = x11.set_fullscreen(true);
        let _ = x11.configure(geometry);
    }

    output.user_data().insert_if_missing(FullscreenSurface::default);
    output
        .user_data()
        .get::<FullscreenSurface>()
        .unwrap()
        .set(window.clone());

    crate::foreign_toplevel::sync(state);
    crate::ext_workspace::ext_workspace_sync(state);
    crate::workspace_windows::sync(state);
}

/// An in-flight slide animation for a workspace switch on one output, like a
/// filmstrip: outgoing windows stay mapped and slide away toward `-dir`,
/// while incoming windows (already mapped off-screen by [`start_transition`],
/// at `dir` distance away) slide the same distance in the same direction to
/// reach their resting position. Only positions animate - sizes are fixed
/// once, by the same [`tiling::apply_layout`] call [`show_workspace`] would
/// otherwise have made.
struct WorkspaceTransition {
    start: Instant,
    duration: Duration,
    /// `1` if `new_idx > old_idx` (incoming slides in from the trailing
    /// edge - the right on the horizontal axis, the bottom on the vertical
    /// one), `-1` otherwise.
    dir: i32,
    /// Axis the slide moves along.
    axis: WorkspaceTransitionAxis,
    /// Slide distance in logical pixels - `output`'s width (horizontal axis)
    /// or height (vertical axis).
    distance: i32,
    /// Each window's resting position before the switch, which it animates
    /// away from.
    outgoing: Vec<(WindowElement, Point<i32, Logical>)>,
    /// Each window's resting position after the switch, which it animates
    /// toward.
    incoming: Vec<(WindowElement, Point<i32, Logical>)>,
}

#[derive(Default)]
struct WorkspaceTransitionSlot(RefCell<Option<WorkspaceTransition>>);

impl WorkspaceTransitionSlot {
    fn get(output: &Output) -> &WorkspaceTransitionSlot {
        output
            .user_data()
            .insert_if_missing(WorkspaceTransitionSlot::default);
        output.user_data().get::<WorkspaceTransitionSlot>().unwrap()
    }
}

/// Whether a workspace-switch slide is in flight on `output` (finished
/// ones are only cleared by the next [`advance_transitions`], which needs a
/// frame to run).
pub(crate) fn transitioning(output: &Output) -> bool {
    WorkspaceTransitionSlot::get(output).0.borrow().is_some()
}

/// Starts an animated slide from `old_idx` to `new_idx` on `output`, mapping
/// `new_idx`'s windows off-screen so [`advance_transitions`] can animate
/// both sets in from there. Returns whether it did - on `false` (animation
/// disabled, nothing to animate, or a fullscreen window is involved), the
/// caller falls back to the instant [`hide_workspace`]/[`show_workspace`]
/// pair. Same when `new_idx` holds a window remembered as fullscreen.
fn start_transition<B: Backend>(
    state: &mut AnvilState<B>,
    output: &Output,
    old_idx: usize,
    new_idx: usize,
) -> bool {
    let duration_ms = state.config.workspaces.transition_ms;
    if duration_ms == 0 {
        return false;
    }

    // Fullscreen rendering bypasses `space` positions entirely (see
    // `render::output_elements`, which draws the fullscreen surface at a
    // fixed (0, 0) regardless of where it's mapped), so animating a
    // position here would be invisible while skipping the fullscreen
    // bookkeeping `hide_workspace`/`show_workspace` do - simpler to just not
    // animate a switch that involves one.
    if output
        .user_data()
        .get::<FullscreenSurface>()
        .and_then(|f| f.get())
        .is_some()
    {
        return false;
    }

    // The same goes for a switch *to* a workspace whose window was
    // fullscreen when it was hidden: only `show_workspace` re-fullscreens it
    // (`restore_fullscreen`), and the animated path never calls that.
    if tiling::TilingState::tree(output, new_idx)
        .windows()
        .into_iter()
        .chain(WorkspaceState::get(output).floating_at(new_idx))
        .any(|w| w.alive() && *WindowHome::get(&w).fullscreen.borrow())
    {
        return false;
    }

    let axis = state.config.workspaces.transition_axis;
    let Some(distance) = state.space.output_geometry(output).map(|g| match axis {
        WorkspaceTransitionAxis::Horizontal => g.size.w,
        WorkspaceTransitionAxis::Vertical => g.size.h,
    }) else {
        return false;
    };
    if distance == 0 {
        return false;
    }

    // A switch landing mid-animation of a previous one finishes that one
    // first, so its incoming windows' current (mid-slide) position isn't
    // mistaken for their resting one.
    finalize_transition(state, output);

    let outgoing: Vec<(WindowElement, Point<i32, Logical>)> = tiling::TilingState::tree(output, old_idx)
        .windows()
        .into_iter()
        .chain(WorkspaceState::get(output).floating_at(old_idx))
        .filter(|w| w.alive())
        .filter_map(|w| state.space.element_location(&w).map(|loc| (w, loc)))
        .collect();

    // `apply_layout` reflows `output`'s *active* workspace, which by the
    // time this runs is already `new_idx` (the caller updates `active`
    // first, same as `show_workspace` relies on).
    tiling::apply_layout(state, output);
    let tiled_incoming = tiling::TilingState::tree(output, new_idx).windows();
    let floating_incoming = map_floating(state, output, new_idx);

    let incoming: Vec<(WindowElement, Point<i32, Logical>)> = tiled_incoming
        .into_iter()
        .chain(floating_incoming)
        .filter(|w| w.alive())
        .filter_map(|w| state.space.element_location(&w).map(|loc| (w, loc)))
        .collect();

    if outgoing.is_empty() && incoming.is_empty() {
        return false;
    }

    let dir: i32 = if new_idx > old_idx { 1 } else { -1 };
    let offscreen = match axis {
        WorkspaceTransitionAxis::Horizontal => Point::from((dir * distance, 0)),
        WorkspaceTransitionAxis::Vertical => Point::from((0, dir * distance)),
    };
    for (window, target) in &incoming {
        state.space.map_element(window.clone(), *target + offscreen, false);
    }

    *WorkspaceTransitionSlot::get(output).0.borrow_mut() = Some(WorkspaceTransition {
        start: Instant::now(),
        duration: Duration::from_millis(duration_ms as u64),
        dir,
        axis,
        distance,
        outgoing,
        incoming,
    });

    true
}

/// Advances every in-flight workspace-switch animation on `output` by one
/// frame. Called from `AnvilState::pre_repaint`, so windows visibly slide
/// under both backends' render loops without either needing to know
/// animations exist.
pub(crate) fn advance_transitions<B: Backend>(state: &mut AnvilState<B>, output: &Output) {
    struct Snapshot {
        elapsed: Duration,
        duration: Duration,
        dir: i32,
        axis: WorkspaceTransitionAxis,
        distance: i32,
        outgoing: Vec<(WindowElement, Point<i32, Logical>)>,
        incoming: Vec<(WindowElement, Point<i32, Logical>)>,
    }

    let snapshot = {
        let transition = WorkspaceTransitionSlot::get(output).0.borrow();
        transition.as_ref().map(|t| Snapshot {
            elapsed: t.start.elapsed(),
            duration: t.duration,
            dir: t.dir,
            axis: t.axis,
            distance: t.distance,
            outgoing: t.outgoing.clone(),
            incoming: t.incoming.clone(),
        })
    };
    let Some(snapshot) = snapshot else {
        return;
    };

    if snapshot.elapsed >= snapshot.duration {
        finalize_transition(state, output);
        return;
    }

    let progress = snapshot.elapsed.as_secs_f32() / snapshot.duration.as_secs_f32();
    let eased = ease_out_cubic(progress.clamp(0.0, 1.0));
    // Outgoing and incoming slide the same way, like a filmstrip: incoming
    // starts off-screen at `dir * distance` (see `start_transition`) and
    // slides down to its resting position, while outgoing slides the same
    // distance in the same direction (`-dir`) away from its resting one.
    let outgoing_shift = (-snapshot.dir as f32 * snapshot.distance as f32 * eased).round() as i32;
    let incoming_shift = (snapshot.dir as f32 * snapshot.distance as f32 * (1.0 - eased)).round() as i32;
    let axis_point = |shift: i32| match snapshot.axis {
        WorkspaceTransitionAxis::Horizontal => Point::from((shift, 0)),
        WorkspaceTransitionAxis::Vertical => Point::from((0, shift)),
    };

    for (window, home) in &snapshot.outgoing {
        if window.alive() {
            state
                .space
                .map_element(window.clone(), *home + axis_point(outgoing_shift), false);
        }
    }
    for (window, target) in &snapshot.incoming {
        if window.alive() {
            state
                .space
                .map_element(window.clone(), *target + axis_point(incoming_shift), false);
        }
    }
}

/// Ends `output`'s in-flight transition (if any) immediately: unmaps the
/// outgoing windows and snaps the incoming ones to their exact resting
/// position - the same end state an instant
/// [`hide_workspace`]/[`show_workspace`] pair would have left behind.
fn finalize_transition<B: Backend>(state: &mut AnvilState<B>, output: &Output) {
    let Some(transition) = WorkspaceTransitionSlot::get(output).0.borrow_mut().take() else {
        return;
    };

    for (window, _) in &transition.outgoing {
        if window.alive() {
            state.space.unmap_elem(window);
        }
    }
    for (window, target) in &transition.incoming {
        if window.alive() {
            state.space.map_element(window.clone(), *target, false);
        }
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let f = t - 1.0;
    f * f * f + 1.0
}

/// Remembers that `window` just received the keyboard focus, for
/// [`focus_most_recent`]. Called from `SeatHandler::focus_changed`, so it
/// covers every way a window gets focused - and must not touch the keyboard,
/// whose lock is held there.
pub(crate) fn note_focused(window: &WindowElement) {
    WindowHome::get(window).focused_at.set(Some(Instant::now()));
}

/// The candidate focused last, or the first one if none ever was.
fn most_recent<T>(candidates: Vec<(Option<Instant>, T)>) -> Option<T> {
    // `max_by_key` returns the last of several equal ones, hence `rev`.
    candidates
        .into_iter()
        .rev()
        .max_by_key(|(focused_at, _)| *focused_at)
        .map(|(_, candidate)| candidate)
}

/// Focuses the window that had the keyboard focus last among those on the
/// active workspaces of `outputs`, or nothing if they are all empty. This is
/// what brings the focus back to where it was when returning to a workspace.
///
/// Monitors that switch together have to be passed together: focusing one
/// after the other would leave the focus on whichever came last.
pub(crate) fn focus_most_recent<B: Backend>(state: &mut AnvilState<B>, outputs: &[Output]) {
    let mut candidates = Vec::new();
    for output in outputs {
        let ws = WorkspaceState::get(output);
        let idx = ws.active();
        let windows = tiling::TilingState::tree(output, idx).windows();
        candidates.extend(
            windows
                .into_iter()
                .chain(ws.floating_at(idx))
                .filter(|w| w.alive())
                .map(|w| (WindowHome::get(&w).focused_at.get(), w)),
        );
    }

    match most_recent(candidates) {
        Some(window) => tiling::raise_and_focus(state, &window),
        None => {
            if let Some(keyboard) = state.seat.get_keyboard() {
                let serial = SERIAL_COUNTER.next_serial();
                keyboard.set_focus(state, None, serial);
            }
        }
    }
}

/// Drops trailing empty workspaces (dynamic mode only), down to a minimum of
/// one and never below the active one.
fn prune_trailing_empty(output: &Output) {
    let ws = WorkspaceState::get(output);
    let active = ws.active();
    let mut count = ws.count();
    while count > 1 && count - 1 != active {
        let idx = count - 1;
        let tiled_empty = tiling::TilingState::tree(output, idx).is_empty();
        let floating_empty = ws.floating_at(idx).is_empty();
        if tiled_empty && floating_empty {
            count -= 1;
        } else {
            break;
        }
    }
    *ws.count.borrow_mut() = count;
}

/// Shows workspace `new_idx` on `output` instead of the current one. Returns
/// whether that was a change. The keyboard focus is left alone: the caller
/// moves it once every output has switched (see [`focus_most_recent`]).
fn set_active<B: Backend>(state: &mut AnvilState<B>, output: &Output, new_idx: usize) -> bool {
    let old_idx = WorkspaceState::get(output).active();
    if old_idx == new_idx {
        return false;
    }

    let ws = WorkspaceState::get(output);
    *ws.active.borrow_mut() = new_idx;
    if new_idx + 1 > ws.count() {
        *ws.count.borrow_mut() = new_idx + 1;
    }

    // `start_transition` (like `show_workspace`) reflows `output`'s
    // *active* workspace via `apply_layout`, which is why `active` is
    // updated above before either runs.
    if !start_transition(state, output, old_idx, new_idx) {
        hide_workspace(state, output, old_idx);
        show_workspace(state, output, new_idx);
    }

    if state.config.workspaces.dynamic {
        prune_trailing_empty(output);
    }
    true
}

/// Switches `output` and every output of its [`switch_group`] to workspace
/// `idx`, and focuses the window there that was focused last.
fn switch_group_to<B: Backend>(state: &mut AnvilState<B>, output: &Output, idx: usize) {
    let outputs = switch_group(&state.config, &state.space, output);
    let mut switched = false;
    for o in &outputs {
        switched |= set_active(state, o, idx);
    }
    if switched {
        focus_most_recent(state, &outputs);
    }
}

/// The output a window (tiled or floating) belongs to, if it has been assigned one.
pub(crate) fn home_output(window: &WindowElement) -> Option<Output> {
    WindowHome::get(window).output.borrow().clone()
}

/// Switches `output` (and every output of its [`switch_group`]) `delta`
/// workspaces over (-1 = previous, +1 = next). No-op if that would go out
/// of bounds.
pub fn switch_workspace<B: Backend>(state: &mut AnvilState<B>, output: &Output, delta: i32) {
    let ws = WorkspaceState::get(output);
    let Some(new_idx) = target_index(
        ws.active(),
        ws.count(),
        delta,
        state.config.workspaces.dynamic,
    ) else {
        return;
    };

    switch_group_to(state, output, new_idx);
    show_overlay(state);
}

/// Moves the currently focused window `delta` workspaces over on its own
/// output (-1 = previous, +1 = next). No-op if nothing is focused or that
/// would go out of bounds. If `follow` is true, the active workspace
/// switches to the window's new one (see [`set_active`]), applying the same
/// `Combined`-mode fan-out as [`switch_workspace`]; otherwise the active
/// workspace stays put and focus returns to the window focused last among
/// those left there.
pub fn move_focused_window<B: Backend>(state: &mut AnvilState<B>, delta: i32, follow: bool) {
    let Some(window) = tiling::current_focused_window(state) else {
        return;
    };

    let (output, was_tiled) = match tiling::locate(state, &window) {
        Some((o, _idx)) => (o, true),
        None => match WindowHome::get(&window).output.borrow().clone() {
            Some(o) => (o, false),
            None => return,
        },
    };

    let ws = WorkspaceState::get(&output);
    let active = ws.active();
    let Some(target_idx) = target_index(active, ws.count(), delta, state.config.workspaces.dynamic)
    else {
        return;
    };
    if target_idx == active {
        return;
    }

    // Pull the window out of its current (active) slot without leaving it
    // registered there.
    if was_tiled {
        tiling::TilingState::tree_mut(&output, active).remove(&window);
    } else {
        WorkspaceState::get(&output)
            .floating_slot(active)
            .retain(|w| w != &window);
    }

    let home = WindowHome::get(&window);
    *home.output.borrow_mut() = Some(output.clone());
    *home.index.borrow_mut() = target_idx;
    if target_idx + 1 > WorkspaceState::get(&output).count() {
        *WorkspaceState::get(&output).count.borrow_mut() = target_idx + 1;
    }

    if was_tiled {
        let area = tiling::tiling_area(&state.space, &output, state.config.gaps.outer as i32);
        tiling::TilingState::tree_mut(&output, target_idx).insert(window.clone(), area, None);
        // Reflows the source workspace (still active) to close the gap the
        // window left; the destination tree is applied whenever it's shown.
        tiling::apply_layout_animated(state, &output);
        state.space.unmap_elem(&window);
    } else {
        WorkspaceState::get(&output)
            .floating_slot(target_idx)
            .push(window.clone());
        if let Some(loc) = state.space.element_location(&window) {
            *home.floating_pos.borrow_mut() = Some(loc);
        }
        state.space.unmap_elem(&window);
    }

    if follow {
        let outputs = switch_group(&state.config, &state.space, &output);
        for o in &outputs {
            set_active(state, o, target_idx);
        }
        if window.alive() {
            tiling::raise_and_focus(state, &window);
        }
    } else {
        focus_most_recent(state, std::slice::from_ref(&output));
        if state.config.workspaces.dynamic {
            prune_trailing_empty(&output);
        }
    }

    show_overlay(state);
}

/// Moves the currently focused window onto the active workspace of the
/// monitor adjacent to its own in `dir` (per the monitor layout), keeping it
/// focused. A tiled window is inserted into the destination's tiling tree; a
/// floating one is centered on the destination monitor. No-op if nothing is
/// focused, there is no monitor in that direction, or the window is its
/// monitor's fullscreen surface.
pub fn move_focused_window_to_monitor<B: Backend>(state: &mut AnvilState<B>, dir: tiling::Direction) {
    let Some(window) = tiling::current_focused_window(state) else {
        return;
    };

    let (source, was_tiled) = match tiling::locate(state, &window) {
        Some((o, _idx)) => (o, true),
        None => match WindowHome::get(&window).output.borrow().clone() {
            Some(o) => (o, false),
            None => return,
        },
    };
    let Some(target) = tiling::output_in_direction(state, &source, dir) else {
        return;
    };
    if source
        .user_data()
        .get::<FullscreenSurface>()
        .and_then(|f| f.get())
        .as_ref()
        == Some(&window)
    {
        return;
    }

    let held_pointer = constrained_pointer_offset(state, &window);

    let source_idx = WorkspaceState::get(&source).active();
    let target_idx = WorkspaceState::get(&target).active();

    if was_tiled {
        tiling::TilingState::tree_mut(&source, source_idx).remove(&window);
    } else {
        WorkspaceState::get(&source)
            .floating_slot(source_idx)
            .retain(|w| w != &window);
    }

    let home = WindowHome::get(&window);
    *home.output.borrow_mut() = Some(target.clone());
    *home.index.borrow_mut() = target_idx;

    if was_tiled {
        let area = tiling::tiling_area(&state.space, &target, state.config.gaps.outer as i32);
        tiling::TilingState::tree_mut(&target, target_idx).insert(window.clone(), area, None);
        tiling::apply_layout_animated(state, &source);
        tiling::apply_layout_animated(state, &target);
    } else {
        WorkspaceState::get(&target)
            .floating_slot(target_idx)
            .push(window.clone());
        tiling::center_on_output(state, &window, &target, window.geometry().size);
        if let Some(loc) = state.space.element_location(&window) {
            *home.floating_pos.borrow_mut() = Some(loc);
        }
    }

    match held_pointer {
        Some(offset) => {
            tiling::raise_and_focus_no_warp(state, &window);
            carry_constrained_pointer(state, &window, offset);
        }
        None => tiling::raise_and_focus(state, &window),
    }
}

/// Where the pointer sits in `window` (relative to its geometry's origin),
/// if the pointer is over it with an active lock or confinement - a game's
/// mouse look, say.
fn constrained_pointer_offset<B: Backend>(
    state: &AnvilState<B>,
    window: &WindowElement,
) -> Option<Point<f64, Logical>> {
    let geo = state.space.element_geometry(window)?;
    let location = state.pointer.current_location();
    if !geo.to_f64().contains(location) {
        return None;
    }
    let focus = state.pointer.current_focus()?;
    let surface = focus.wl_surface()?;
    let window_surface = window.wl_surface()?;
    if !surface.same_client_as(&window_surface.id()) {
        return None;
    }
    let pointer = state.pointer.clone();
    with_pointer_constraint(&surface, &pointer, |c| c.is_some_and(|c| c.is_active()))
        .then(|| location - geo.loc.to_f64())
}

/// Puts the pointer back at `offset` inside `window` after the window moved,
/// so a locked or confined pointer goes along with it. Left behind, the
/// pointer's next move hit whatever was now under it, which ended the lock
/// without the client noticing: a game kept waiting for mouse motion that
/// never came, under a cursor it had hidden. Only the location changes, with
/// no motion event: the pointer stays on the same surface at the same
/// surface-local position, and a locked pointer must not send motion anyway.
fn carry_constrained_pointer<B: Backend>(
    state: &mut AnvilState<B>,
    window: &WindowElement,
    offset: Point<f64, Logical>,
) {
    let Some(geo) = state.space.element_geometry(window) else {
        return;
    };
    let max_x = (geo.size.w - 1).max(0) as f64;
    let max_y = (geo.size.h - 1).max(0) as f64;
    let offset = Point::from((offset.x.clamp(0.0, max_x), offset.y.clamp(0.0, max_y)));
    state.pointer.set_location(geo.loc.to_f64() + offset);
}

/// Moves `window` to workspace `target_idx` of `target` (possibly another
/// output), wherever it currently lives - unlike [`move_focused_window`]/
/// [`move_focused_window_to_monitor`] the window needn't be focused and
/// neither end needs to be the active workspace. Backs the workspace
/// overview's drag-and-drop. In dynamic mode `target_idx` may be one past
/// the last workspace, which creates it. Returns whether the window moved.
pub(crate) fn move_window_to<B: Backend>(
    state: &mut AnvilState<B>,
    window: &WindowElement,
    target: &Output,
    target_idx: usize,
) -> bool {
    let Some((source, source_idx)) = window_home(window) else {
        return false;
    };
    if !window.alive() || (&source == target && source_idx == target_idx) {
        return false;
    }
    if source
        .user_data()
        .get::<FullscreenSurface>()
        .and_then(|f| f.get())
        .as_ref()
        == Some(window)
    {
        return false;
    }
    let dynamic = state.config.workspaces.dynamic;
    if target_idx >= WorkspaceState::get(target).count() && !(dynamic && target_idx == WorkspaceState::get(target).count()) {
        return false;
    }

    // Settle in-flight slide animations so every position read below is a
    // resting one.
    finalize_transition(state, &source);
    finalize_transition(state, target);

    let was_tiled = !is_floating(window);
    let was_focused = tiling::current_focused_window(state).as_ref() == Some(window);
    let source_visible = WorkspaceState::get(&source).active() == source_idx;
    let target_visible = WorkspaceState::get(target).active() == target_idx;
    let previous_loc = state.space.element_location(window);

    if was_tiled {
        tiling::TilingState::tree_mut(&source, source_idx).remove(window);
    } else {
        WorkspaceState::get(&source)
            .floating_slot(source_idx)
            .retain(|w| w != window);
    }

    let home = WindowHome::get(window);
    *home.output.borrow_mut() = Some(target.clone());
    *home.index.borrow_mut() = target_idx;
    {
        let ws = WorkspaceState::get(target);
        if target_idx + 1 > ws.count() {
            *ws.count.borrow_mut() = target_idx + 1;
        }
    }

    if was_tiled {
        let area = tiling::tiling_area(&state.space, target, state.config.gaps.outer as i32);
        tiling::TilingState::tree_mut(target, target_idx).insert(window.clone(), area, None);
    } else {
        // Keep the spot on the same monitor; centre it when it changes
        // monitor, since the old coordinates belong to another screen.
        let pos = if &source == target {
            previous_loc.or(*home.floating_pos.borrow())
        } else {
            None
        }
        .or_else(|| {
            let geo = state.space.output_geometry(target)?;
            let size = window.geometry().size;
            Some(Point::from((
                geo.loc.x + ((geo.size.w - size.w) / 2).max(0),
                geo.loc.y + ((geo.size.h - size.h) / 2).max(0),
            )))
        });
        *home.floating_pos.borrow_mut() = pos;
        WorkspaceState::get(target).floating_slot(target_idx).push(window.clone());
    }

    if !target_visible {
        if source_visible {
            state.space.unmap_elem(window);
        }
    } else if was_tiled {
        tiling::apply_layout_animated(state, target);
    } else if let Some(pos) = *home.floating_pos.borrow() {
        state.space.map_element(window.clone(), pos, false);
    }
    if source_visible && was_tiled {
        tiling::apply_layout_animated(state, &source);
    }

    if target_visible && window.alive() {
        tiling::raise_and_focus_no_warp(state, window);
    } else if was_focused {
        focus_most_recent(state, std::slice::from_ref(&source));
    }

    if dynamic {
        prune_trailing_empty(&source);
        prune_trailing_empty(target);
    }

    crate::foreign_toplevel::sync(state);
    crate::ext_workspace::ext_workspace_sync(state);
    crate::workspace_windows::sync(state);
    true
}

/// One window as the workspace overview draws it.
#[derive(Clone)]
pub(crate) struct OverviewWindow {
    pub window: WindowElement,
    /// Where it sits on its output, in output-local logical pixels.
    pub rect: Rectangle<i32, Logical>,
    pub title: String,
    pub floating: bool,
}

/// One output's workspaces as the workspace overview draws them.
#[derive(Clone)]
pub(crate) struct OverviewOutput {
    pub output: Output,
    pub name: String,
    pub size: Size<i32, Logical>,
    pub active: usize,
    pub count: usize,
    /// Windows of each workspace, back to front (tiled before floating).
    pub workspaces: Vec<Vec<OverviewWindow>>,
}

/// Every output with every workspace's windows and where they sit - tiled
/// windows from their layout tree (hidden workspaces aren't mapped, so the
/// space can't tell), floating ones from their remembered position. Outputs
/// are ordered top-to-bottom, left-to-right.
pub(crate) fn overview_snapshot<B: Backend>(state: &AnvilState<B>) -> Vec<OverviewOutput> {
    let mut outputs: Vec<(Output, Rectangle<i32, Logical>)> = state
        .space
        .outputs()
        .filter_map(|o| state.space.output_geometry(o).map(|g| (o.clone(), g)))
        .collect();
    outputs.sort_by_key(|(_, g)| (g.loc.y, g.loc.x));

    outputs
        .into_iter()
        .map(|(output, geo)| {
            let ws = WorkspaceState::get(&output);
            let (active, count) = (ws.active(), ws.count());
            let area = tiling::tiling_area(&state.space, &output, state.config.gaps.outer as i32);
            let bounds = Rectangle::from_size(geo.size);
            let describe = |window: &WindowElement, rect: Rectangle<i32, Logical>, floating: bool| {
                OverviewWindow {
                    window: window.clone(),
                    rect: rect.intersection(bounds).unwrap_or(rect),
                    title: crate::foreign_toplevel::title_and_app_id(&window.0).0,
                    floating,
                }
            };

            let workspaces = (0..count)
                .map(|idx| {
                    let mut windows = Vec::new();
                    for (window, mut rect) in tiling::TilingState::tree(&output, idx)
                        .layout(area, state.config.gaps.inner as i32)
                    {
                        if window.alive() {
                            rect.loc -= geo.loc;
                            windows.push(describe(&window, rect, false));
                        }
                    }
                    for window in ws.floating_at(idx).into_iter().filter(|w| w.alive()) {
                        let size = window.geometry().size;
                        let loc = if idx == active {
                            state.space.element_location(&window)
                        } else {
                            *WindowHome::get(&window).floating_pos.borrow()
                        }
                        .map(|l| l - geo.loc)
                        .unwrap_or_else(|| {
                            Point::from(((geo.size.w - size.w) / 2, (geo.size.h - size.h) / 2))
                        });
                        windows.push(describe(&window, Rectangle::new(loc, size), true));
                    }
                    windows
                })
                .collect();

            OverviewOutput {
                name: output.name(),
                size: geo.size,
                active,
                count,
                workspaces,
                output,
            }
        })
        .collect()
}

/// Activates workspace `idx` on `output`, e.g. in response to the
/// `ext-workspace-v1` protocol's `activate` request. Applies the same
/// `Combined`-mode fan-out as [`switch_workspace`]. `idx` is expected to
/// name a workspace that already exists (protocol clients only ever hold
/// handles for workspaces we've told them about), so unlike
/// [`switch_workspace`]/[`move_focused_window`] this doesn't validate it
/// against `count`/`dynamic` first.
pub fn activate_workspace<B: Backend>(state: &mut AnvilState<B>, output: &Output, idx: usize) {
    switch_group_to(state, output, idx);
    show_overlay(state);
}

/// `(active, count)` for `output`'s workspaces, for the dot overlay.
pub fn overlay_info(output: &Output) -> (usize, usize) {
    let ws = WorkspaceState::get(output);
    (ws.active(), ws.count())
}

/// Every window belonging to `output`, across *every* workspace it has (not
/// just the active one) - tiled and floating alike.
pub(crate) fn windows_on_output(output: &Output) -> Vec<WindowElement> {
    let mut windows: Vec<WindowElement> = tiling::TilingState::all(output)
        .iter()
        .flat_map(tiling::TilingLayout::windows)
        .collect();
    windows.extend(
        WorkspaceState::get(output)
            .floating
            .borrow()
            .iter()
            .flatten()
            .cloned(),
    );
    windows
}

/// Every window the compositor currently knows about, across every output
/// and workspace. Used by [`crate::foreign_toplevel`] to list every running
/// app regardless of which workspace currently hides it - unlike
/// `state.space.elements()`, which only sees the *visible* (active-workspace)
/// ones.
pub(crate) fn all_windows<B: Backend>(state: &AnvilState<B>) -> Vec<WindowElement> {
    state.all_outputs().flat_map(windows_on_output).collect()
}

/// The output+workspace `window` is currently homed to (tiled or floating),
/// if it's been assigned one yet (see [`assign_new_window`]/[`mark_floating`]).
pub(crate) fn window_home(window: &WindowElement) -> Option<(Output, usize)> {
    let home = WindowHome::get(window);
    let output = home.output.borrow().clone()?;
    Some((output, *home.index.borrow()))
}

/// Makes sure `output` has at least `count` workspaces, adding empty ones.
pub(crate) fn ensure_workspaces(output: &Output, count: usize) {
    let ws = WorkspaceState::get(output);
    if count > ws.count() {
        *ws.count.borrow_mut() = count;
    }
}

/// Where a floating `window` is to appear when its workspace is shown: the
/// spot remembered when the workspace was last hidden (or the window last
/// moved). The live position of a *visible* window is in the space instead.
pub(crate) fn floating_position(window: &WindowElement) -> Option<Point<i32, Logical>> {
    *WindowHome::get(window).floating_pos.borrow()
}

/// Sets the spot [`floating_position`] reports; a hidden window appears
/// there when its workspace is shown.
pub(crate) fn set_floating_position(window: &WindowElement, pos: Point<i32, Logical>) {
    *WindowHome::get(window).floating_pos.borrow_mut() = Some(pos);
}

/// Whether `window` is currently floating rather than tiled. `false` for a
/// window with no home yet.
pub(crate) fn is_floating(window: &WindowElement) -> bool {
    let Some((output, idx)) = window_home(window) else {
        return false;
    };
    WorkspaceState::get(&output).floating_at(idx).contains(window)
}

/// Raises `window` to the top of the stack, then keeps every floating window
/// of the same workspace above it when `window` is tiled - floating windows
/// stay on top of tiled ones even when unfocused.
pub(crate) fn raise_window(space: &mut Space<WindowElement>, window: &WindowElement) {
    space.raise_element(window, true);
    let Some((output, idx)) = window_home(window) else {
        return;
    };
    let floating = WorkspaceState::get(&output).floating_at(idx);
    if floating.contains(window) {
        return;
    }
    for float in floating {
        space.raise_element(&float, false);
    }
}

/// Switches to whichever workspace `window` is homed to (if it isn't
/// already the active one on its output) and focuses it. Backs the
/// `zwlr_foreign_toplevel_handle_v1.activate` request - see
/// [`crate::foreign_toplevel`].
pub(crate) fn activate_window<B: Backend>(state: &mut AnvilState<B>, window: &WindowElement) {
    if let Some((output, idx)) = window_home(window)
        && idx != WorkspaceState::get(&output).active()
    {
        activate_workspace(state, &output, idx);
    }
    if window.alive() {
        tiling::raise_and_focus(state, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::output::{PhysicalProperties, Subpixel};

    /// Outputs named `names` in a space, with `mode` and `detached` ones.
    fn setup(mode: WorkspaceMode, names: &[&str], detached: &[&str]) -> (Config, Space<WindowElement>, Vec<Output>) {
        let mut config = Config::default();
        config.workspaces.mode = mode;
        for name in detached {
            config.outputs.entry(name.to_string()).or_default().detached_workspaces = true;
        }
        let mut space = Space::default();
        let outputs: Vec<Output> = names
            .iter()
            .map(|name| {
                let properties = PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: Subpixel::Unknown,
                    make: String::new(),
                    model: String::new(),
                    serial_number: String::new(),
                };
                Output::new(name.to_string(), properties)
            })
            .collect();
        for output in &outputs {
            space.map_output(output, (0, 0));
        }
        (config, space, outputs)
    }

    fn group_names(config: &Config, space: &Space<WindowElement>, output: &Output) -> Vec<String> {
        switch_group(config, space, output).iter().map(Output::name).collect()
    }

    #[test]
    fn a_detached_monitor_switches_alone_and_the_rest_without_it() {
        let (config, space, outputs) = setup(WorkspaceMode::Combined, &["A", "B", "C"], &["B"]);
        assert_eq!(group_names(&config, &space, &outputs[0]), ["A", "C"]);
        assert_eq!(group_names(&config, &space, &outputs[1]), ["B"]);
        assert_eq!(group_names(&config, &space, &outputs[2]), ["A", "C"]);
    }

    #[test]
    fn combined_monitors_switch_together_and_split_ones_alone() {
        let (config, space, outputs) = setup(WorkspaceMode::Combined, &["A", "B"], &[]);
        assert_eq!(group_names(&config, &space, &outputs[1]), ["A", "B"]);
        let (config, space, outputs) = setup(WorkspaceMode::PerMonitor, &["A", "B"], &["B"]);
        assert_eq!(group_names(&config, &space, &outputs[0]), ["A"]);
        assert_eq!(group_names(&config, &space, &outputs[1]), ["B"]);
    }

    #[test]
    fn a_new_monitor_joins_the_group_but_never_a_detached_one() {
        let (config, space, outputs) = setup(WorkspaceMode::Combined, &["A", "B", "C"], &["A"]);
        *WorkspaceState::get(&outputs[0]).active.borrow_mut() = 3;
        *WorkspaceState::get(&outputs[1]).active.borrow_mut() = 1;
        init_output(&config, &space, &outputs[2]);
        assert_eq!(WorkspaceState::get(&outputs[2]).active(), 1);
        init_output(&config, &space, &outputs[0]);
        assert_eq!(WorkspaceState::get(&outputs[0]).active(), 0);
    }

    #[test]
    fn the_window_focused_last_gets_the_focus_back() {
        let first = Instant::now();
        let later = first + Duration::from_secs(1);
        assert_eq!(
            most_recent(vec![(None, "a"), (Some(first), "b"), (Some(later), "c"), (None, "d")]),
            Some("c")
        );
        assert_eq!(
            most_recent(vec![(Some(later), "a"), (Some(first), "b")]),
            Some("a")
        );
    }

    #[test]
    fn the_first_window_gets_the_focus_if_none_ever_had_it() {
        assert_eq!(most_recent(vec![(None, "a"), (None, "b")]), Some("a"));
        assert_eq!(most_recent::<&str>(vec![]), None);
    }

    #[test]
    fn target_index_steps_within_bounds() {
        assert_eq!(target_index(1, 4, 1, false), Some(2));
        assert_eq!(target_index(1, 4, -1, false), Some(0));
    }

    #[test]
    fn target_index_fixed_mode_clamps_at_edges() {
        assert_eq!(target_index(0, 4, -1, false), None);
        assert_eq!(target_index(3, 4, 1, false), None);
    }

    #[test]
    fn target_index_dynamic_mode_grows_past_the_last_workspace() {
        assert_eq!(target_index(3, 4, 1, true), Some(4));
        // Still can't go negative even when dynamic.
        assert_eq!(target_index(0, 4, -1, true), None);
    }
}

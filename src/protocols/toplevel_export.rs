//! Server side of `hyprland-toplevel-export-v1`: pictures of single windows.
//!
//! Made for the window previews in the shell's dock. Quickshell's
//! `ScreencopyView` shows a window (a `Toplevel` from
//! `wlr-foreign-toplevel-management`, see [`crate::foreign_toplevel`])
//! through exactly this protocol and no other, which is why it is Hyprland's
//! rather than one of this compositor's own.
//!
//! Unlike `crate::screencopy`, which reads back a frame an output has just
//! rendered, a window is drawn here into an offscreen buffer of its own. So
//! windows that are covered or on another workspace work too, with the
//! content they last had (a window nobody sees gets no frame callbacks and
//! usually stops drawing).
//!
//! - **Permission**: the same per-executable gate as for screen captures
//!   (see `crate::screencopy`'s module doc). Copies by an executable the user
//!   has yet to decide about are held until the prompt is answered. While the
//!   screen is locked every copy fails.
//! - **Size**: the compositor chooses the size of a frame, and it is never
//!   larger than [`MAX_EDGE`]: the pictures are for previews, and reading
//!   back several full-size windows many times a second would slow down
//!   everything else. Recording a window at full size is not what this is for.
//! - **Rate**: a client showing a live preview asks for the next frame as soon
//!   as it has one. Such a copy (`ignore_damage` 0) waits until the window has
//!   new content and [`MIN_INTERVAL`] has passed. The waiting is a timer that
//!   only runs while copies wait, so without previews this costs nothing.
//!
//! Not supported: `overlay_cursor` (ignored), `capture_toplevel` (it names a
//! window by an address only Hyprland has; the frame fails) and dmabufs.

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, ImportAll, Offscreen, Renderer, Texture,
            damage::OutputDamageTracker,
            element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
            gles::GlesRenderbuffer,
            utils::{CommitCounter, RendererSurfaceStateUserData},
        },
    },
    desktop::space::SpaceElement,
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::{ClientId, GlobalId, ObjectId},
            protocol::{wl_buffer::WlBuffer, wl_shm},
        },
    },
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
    wayland::{Dispatch2, GlobalDispatch2},
};

use crate::{
    foreign_toplevel::ToplevelData,
    ironland_protocols::toplevel_export::{
        hyprland_toplevel_export_frame_v1::{self, HyprlandToplevelExportFrameV1},
        hyprland_toplevel_export_manager_v1::{self, HyprlandToplevelExportManagerV1},
    },
    shell::WindowElement,
    state::{AnvilState, Backend, ClientState},
};

/// The longer side of an exported picture, at most.
const MAX_EDGE: i32 = 480;

/// How many times larger than the picture a window is drawn, at most.
const MAX_OVERSAMPLE: i32 = 4;

/// Time between two pictures of a window for a client that wants them live.
const MIN_INTERVAL: Duration = Duration::from_millis(66);

/// Implemented by the compositor state so this module's dispatch code doesn't
/// depend on [`AnvilState`] directly.
pub trait ToplevelExportHandler: 'static {
    fn toplevel_export_state(&mut self) -> &mut ToplevelExportState;
    /// A client asked for `copy`; it has been checked against the protocol.
    fn copy_toplevel(&mut self, client: &Client, copy: PendingCopy);
}

/// State of the `hyprland_toplevel_export_manager_v1` global.
#[derive(Debug)]
pub struct ToplevelExportState {
    global: GlobalId,
    /// Copies asked for but not made yet.
    pending: Vec<PendingCopy>,
    /// Whether the timer working on `pending` is running.
    scheduled: bool,
}

impl ToplevelExportState {
    pub fn new<D>(dh: &DisplayHandle) -> Self
    where
        D: GlobalDispatch<HyprlandToplevelExportManagerV1, ManagerGlobalData> + 'static,
    {
        ToplevelExportState {
            global: dh.create_global::<D, HyprlandToplevelExportManagerV1, _>(2, ManagerGlobalData),
            pending: Vec::new(),
            scheduled: false,
        }
    }

    #[allow(dead_code)]
    pub fn global(&self) -> GlobalId {
        self.global.clone()
    }
}

/// One `copy` request waiting to be completed.
#[derive(Debug)]
pub struct PendingCopy {
    frame: HyprlandToplevelExportFrameV1,
    buffer: WlBuffer,
    window: WindowElement,
    size: Size<i32, Physical>,
    /// Wait until the window differs from the client's last picture of it.
    wait_for_damage: bool,
    client: ClientId,
    /// The client's executable, which the permission belongs to.
    subject: String,
}

/// Global data for the manager global (nothing to carry).
#[derive(Debug)]
pub struct ManagerGlobalData;

/// User data of a bound manager (nothing to carry).
#[derive(Debug)]
pub struct ManagerToken;

/// User data of a frame object.
#[derive(Debug)]
pub struct FrameData {
    /// The window and the size its picture was announced with; `None` for a
    /// frame that has already failed.
    source: Option<(WindowElement, Size<i32, Physical>)>,
    copied: AtomicBool,
}

/// What a window's surfaces have committed so far: changes whenever its
/// content does.
type Content = Vec<(ObjectId, CommitCounter)>;

/// In a window's user data: when each client last got a picture of it, and of
/// what content.
#[derive(Default)]
struct LastCopies(Mutex<HashMap<ClientId, (Instant, Content)>>);

fn content_of(window: &WindowElement) -> Content {
    let mut content = Vec::new();
    window.with_surfaces(|surface, states| {
        if let Some(state) = states.data_map.get::<RendererSurfaceStateUserData>() {
            content.push((surface.id(), state.lock().unwrap().current_commit()));
        }
    });
    content
}

/// The size of the picture of a window of size `window`: the same shape, no
/// side longer than [`MAX_EDGE`]. `None` for a window without a size.
fn export_size(window: Size<i32, Logical>) -> Option<Size<i32, Physical>> {
    if window.w <= 0 || window.h <= 0 {
        return None;
    }
    let scale = (f64::from(MAX_EDGE) / f64::from(window.w.max(window.h))).min(1.0);
    let scaled = |side: i32| ((f64::from(side) * scale).round() as i32).max(1);
    Some(Size::from((scaled(window.w), scaled(window.h))))
}

/// The size of `window`'s own content, without the compositor's header bar
/// and the client's shadows.
fn content_geometry(window: &WindowElement) -> Rectangle<i32, Logical> {
    SpaceElement::geometry(&window.0)
}

/// Scales a picture of 4-byte pixels down by a whole `factor` to `size`, by
/// averaging.
fn shrink(pixels: &[u8], size: Size<i32, Physical>, factor: usize) -> Vec<u8> {
    let (w, h) = (size.w as usize, size.h as usize);
    let row = w * factor * 4;
    let area = (factor * factor) as u32;
    let mut out = Vec::with_capacity(w * h * 4);
    let mut sums = vec![[0u32; 4]; w];
    for block in pixels.chunks_exact(row * factor).take(h) {
        sums.fill([0; 4]);
        for line in block.chunks_exact(row) {
            for (sum, run) in sums.iter_mut().zip(line.chunks_exact(factor * 4)) {
                for pixel in run.chunks_exact(4) {
                    for (s, p) in sum.iter_mut().zip(pixel) {
                        *s += u32::from(*p);
                    }
                }
            }
        }
        out.extend(sums.iter().flatten().map(|sum| (sum / area) as u8));
    }
    out
}

/// Draws `window` into an offscreen buffer and returns it scaled to `size`, as
/// tightly packed `Argb8888` rows from the top. `None` if it has nothing to
/// show or the renderer fails.
pub fn render_window<R>(
    renderer: &mut R,
    window: &WindowElement,
    size: Size<i32, Physical>,
) -> Option<Vec<u8>>
where
    R: Renderer + ImportAll + ExportMem + Offscreen<GlesRenderbuffer> + Bind<GlesRenderbuffer>,
    R::TextureId: Texture + Clone + 'static,
{
    let geometry = content_geometry(window);
    if geometry.is_empty() {
        return None;
    }
    // The GPU only looks at the four nearest pixels when it scales down, so
    // text in a much smaller picture turns into noise. Drawn larger (but not
    // larger than the window) and then averaged it stays recognizable.
    let oversample = (geometry.size.w / size.w).clamp(1, MAX_OVERSAMPLE);
    let drawn: Size<i32, Physical> = (size.w * oversample, size.h * oversample).into();
    let scale = Scale {
        x: f64::from(drawn.w) / f64::from(geometry.size.w),
        y: f64::from(drawn.h) / f64::from(geometry.size.h),
    };
    let location = (Point::from((0, 0)) - geometry.loc).to_physical_precise_round(scale);

    // The window itself rather than the `WindowElement`: no header bar, no
    // rounded corners, no VM badge.
    let elements: Vec<WaylandSurfaceRenderElement<R>> =
        AsRenderElements::render_elements(&window.0, renderer, location, scale, 1.0);
    if elements.is_empty() {
        return None;
    }

    let buffer_size = (drawn.w, drawn.h).into();
    let failed = |step: &'static str| tracing::warn!(step, "toplevel export: could not draw a window");
    let mut offscreen: GlesRenderbuffer = renderer
        .create_buffer(Fourcc::Argb8888, buffer_size)
        .inspect_err(|_| failed("allocate"))
        .ok()?;
    let mut framebuffer = renderer
        .bind(&mut offscreen)
        .inspect_err(|_| failed("bind"))
        .ok()?;
    OutputDamageTracker::new(drawn, scale, Transform::Normal)
        .render_output(renderer, &mut framebuffer, 0, &elements, [0.0; 4])
        .inspect_err(|_| failed("render"))
        .ok()?;
    let mapping = renderer
        .copy_framebuffer(&framebuffer, Rectangle::from_size(buffer_size), Fourcc::Argb8888)
        .inspect_err(|_| failed("read back"))
        .ok()?;
    let pixels = renderer
        .map_texture(&mapping)
        .inspect_err(|_| failed("map"))
        .ok()?;
    let pixels = pixels.get(..drawn.w as usize * drawn.h as usize * 4)?;
    Some(if oversample > 1 {
        shrink(pixels, size, oversample as usize)
    } else {
        pixels.to_vec()
    })
}

impl<B: Backend> ToplevelExportHandler for AnvilState<B> {
    fn toplevel_export_state(&mut self) -> &mut ToplevelExportState {
        &mut self.toplevel_export_state
    }

    fn copy_toplevel(&mut self, client: &Client, mut copy: PendingCopy) {
        copy.subject = client
            .get_data::<ClientState>()
            .and_then(|data| data.capture_identity.get())
            .cloned()
            .unwrap_or_else(|| "an unidentified application".to_string());
        if self.screencopy.grant(&copy.subject).is_none() {
            // Goes on in `internal_prompt_resolved`.
            self.permission_prompt.queue_internal(
                crate::permission_prompt::PromptKind::Capture,
                copy.subject.clone(),
                "capture your screen".to_string(),
            );
            self.request_redraw();
        }
        self.toplevel_export_state.pending.push(copy);
        self.schedule_toplevel_exports();
    }
}

impl<B: Backend> AnvilState<B> {
    /// Starts working on the waiting copies, unless that is already going on.
    /// Call it when a copy is added or a permission was decided.
    pub(crate) fn schedule_toplevel_exports(&mut self) {
        if self.toplevel_export_state.scheduled {
            return;
        }
        let timer = Timer::immediate();
        let inserted = self.handle.insert_source(timer, |_, _, state| {
            if state.run_toplevel_exports() {
                TimeoutAction::ToDuration(MIN_INTERVAL)
            } else {
                state.toplevel_export_state.scheduled = false;
                TimeoutAction::Drop
            }
        });
        self.toplevel_export_state.scheduled = inserted.is_ok();
    }

    /// Completes every copy that can be, and returns whether any is left that
    /// time or new content will complete (one waiting for the user's
    /// permission isn't).
    fn run_toplevel_exports(&mut self) -> bool {
        let mut left = false;
        for copy in std::mem::take(&mut self.toplevel_export_state.pending) {
            match self.screencopy.grant(&copy.subject) {
                None => {
                    self.toplevel_export_state.pending.push(copy);
                    continue;
                }
                Some(false) => {
                    copy.frame.failed();
                    continue;
                }
                Some(true) => {}
            }
            if self.lock.is_locked() || !copy.window.alive() || !copy.buffer.is_alive() {
                copy.frame.failed();
                continue;
            }

            let now = Instant::now();
            let content = content_of(&copy.window);
            let last = copy.window.0.user_data().get_or_insert_threadsafe(LastCopies::default);
            let due = !copy.wait_for_damage
                || last
                    .0
                    .lock()
                    .unwrap()
                    .get(&copy.client)
                    .is_none_or(|(at, seen)| now.duration_since(*at) >= MIN_INTERVAL && *seen != content);
            if !due {
                self.toplevel_export_state.pending.push(copy);
                left = true;
                continue;
            }

            let written = self
                .backend_data
                .export_window(&copy.window, copy.size)
                .is_some_and(|pixels| {
                    crate::screencopy::write_shm_argb8888(
                        &copy.buffer,
                        &pixels,
                        copy.size.w as u32,
                        copy.size.h as u32,
                    )
                });
            if !written {
                copy.frame.failed();
                continue;
            }

            // A window that was resized since the frame was announced is in
            // the picture with the wrong shape: forget what the client has
            // seen, so its next copy doesn't wait for more changes.
            let same_size = export_size(content_geometry(&copy.window).size) == Some(copy.size);
            let seen = if same_size { content } else { Content::new() };
            last.0.lock().unwrap().insert(copy.client, (now, seen));

            if copy.wait_for_damage {
                copy.frame.damage(0, 0, copy.size.w as u32, copy.size.h as u32);
            }
            copy.frame.flags(hyprland_toplevel_export_frame_v1::Flags::empty());
            let time: Duration = self.clock.now().into();
            let secs = time.as_secs();
            copy.frame.ready((secs >> 32) as u32, secs as u32, time.subsec_nanos());
        }
        left
    }
}

impl<D> GlobalDispatch2<HyprlandToplevelExportManagerV1, D> for ManagerGlobalData
where
    D: ToplevelExportHandler
        + Dispatch<HyprlandToplevelExportManagerV1, ManagerToken>
        + Dispatch<HyprlandToplevelExportFrameV1, FrameData>,
{
    fn bind(
        &self,
        _state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<HyprlandToplevelExportManagerV1>,
        data_init: &mut DataInit<'_, D>,
    ) {
        data_init.init(resource, ManagerToken);
    }
}

/// Creates a frame for a picture of `window` and announces its buffer, or
/// fails it if there is nothing to take a picture of.
fn announce_frame<D>(
    id: New<HyprlandToplevelExportFrameV1>,
    window: Option<WindowElement>,
    data_init: &mut DataInit<'_, D>,
) where
    D: Dispatch<HyprlandToplevelExportFrameV1, FrameData> + 'static,
{
    let source = window
        .filter(|window| window.alive())
        .and_then(|window| {
            let size = export_size(content_geometry(&window).size)?;
            Some((window, size))
        });
    let size = source.as_ref().map(|(_, size)| *size);
    let frame = data_init.init(
        id,
        FrameData {
            source,
            copied: AtomicBool::new(false),
        },
    );
    let Some(size) = size else {
        frame.failed();
        return;
    };
    let (w, h) = (size.w as u32, size.h as u32);
    frame.buffer(wl_shm::Format::Argb8888, w, h, w * 4);
    frame.buffer_done();
}

impl<D> Dispatch2<HyprlandToplevelExportManagerV1, D> for ManagerToken
where
    D: ToplevelExportHandler + Dispatch<HyprlandToplevelExportFrameV1, FrameData>,
{
    fn request(
        &self,
        _state: &mut D,
        _client: &Client,
        _manager: &HyprlandToplevelExportManagerV1,
        request: hyprland_toplevel_export_manager_v1::Request,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        use hyprland_toplevel_export_manager_v1::Request;
        match request {
            Request::CaptureToplevel { frame, .. } => announce_frame(frame, None, data_init),
            Request::CaptureToplevelWithWlrToplevelHandle { frame, handle, .. } => {
                let window = handle.data::<ToplevelData>().map(|data| data.window().clone());
                announce_frame(frame, window, data_init);
            }
            Request::Destroy => {}
        }
    }
}

impl<D: ToplevelExportHandler> Dispatch2<HyprlandToplevelExportFrameV1, D> for FrameData {
    fn request(
        &self,
        state: &mut D,
        client: &Client,
        frame: &HyprlandToplevelExportFrameV1,
        request: hyprland_toplevel_export_frame_v1::Request,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        use hyprland_toplevel_export_frame_v1::Request;
        match request {
            Request::Copy {
                buffer,
                ignore_damage,
            } => {
                if self.copied.swap(true, Ordering::Relaxed) {
                    frame.post_error(
                        hyprland_toplevel_export_frame_v1::Error::AlreadyUsed,
                        "this frame was already used for a copy",
                    );
                    return;
                }
                let Some((window, size)) = self.source.clone() else {
                    // Has already been told that it failed.
                    return;
                };
                state.copy_toplevel(
                    client,
                    PendingCopy {
                        frame: frame.clone(),
                        buffer,
                        window,
                        size,
                        wait_for_damage: ignore_damage == 0,
                        client: client.id(),
                        subject: String::new(),
                    },
                );
            }
            Request::Destroy => {}
        }
    }

    fn destroyed(&self, state: &mut D, _client: ClientId, frame: &HyprlandToplevelExportFrameV1) {
        state
            .toplevel_export_state()
            .pending
            .retain(|copy| &copy.frame != frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_keep_the_shape_and_stay_small() {
        let size = |w, h| export_size(Size::from((w, h))).map(|size| (size.w, size.h));
        assert_eq!(size(2560, 1440), Some((480, 270)));
        assert_eq!(size(720, 1440), Some((240, 480)));
        assert_eq!(size(300, 200), Some((300, 200)), "small windows aren't blown up");
        assert_eq!(size(10_000, 2), Some((480, 1)), "no side vanishes");
        assert_eq!(size(0, 100), None);
    }

    #[test]
    fn shrinking_averages_each_block() {
        // 4x2 pixels, each with four equal bytes, make 2x1.
        let pixels: Vec<u8> = [0, 100, 8, 8, 100, 200, 8, 8].into_iter().flat_map(|n: u8| [n; 4]).collect();
        assert_eq!(shrink(&pixels, Size::from((2, 1)), 2), [100, 100, 100, 100, 8, 8, 8, 8]);
    }
}

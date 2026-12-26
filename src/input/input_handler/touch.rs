use super::*;

/// How far (relative, per side) a device's active area may differ from an
/// output's physical size to still count as built into it. EDIDs often round
/// to whole centimetres, and a touch layer can reach past the panel.
const SIZE_TOLERANCE: f64 = 0.1;

/// A connected pen or touch device.
#[derive(Debug)]
pub(crate) struct AbsoluteDevice {
    /// Its key in the config's `[input_mapping]`.
    name: Option<String>,
    /// Physical size of the active area in mm.
    size: Option<(f64, f64)>,
    /// Whether the user was told that several outputs fit this device.
    warned: std::cell::Cell<bool>,
}

impl AbsoluteDevice {
    pub(crate) fn new(sysname: &str, size: Option<(f64, f64)>) -> Self {
        AbsoluteDevice {
            name: crate::config::tablets::hardware_name(sysname),
            size,
            warned: Default::default(),
        }
    }
}

/// Which output a device appears to be built into, going by physical size.
#[derive(Debug, PartialEq, Eq)]
enum SizeMatch {
    One(usize),
    /// Several outputs fit, so the size says nothing.
    Ambiguous,
    None,
}

fn match_by_size(device: (f64, f64), outputs: impl IntoIterator<Item = (i32, i32)>) -> SizeMatch {
    let fits =
        |device: f64, output: i32| (device / f64::from(output) - 1.0).abs() <= SIZE_TOLERANCE;
    let mut fitting = outputs
        .into_iter()
        .enumerate()
        .filter(|(_, (w, h))| *w > 0 && *h > 0 && fits(device.0, *w) && fits(device.1, *h))
        .map(|(index, _)| index);
    match (fitting.next(), fitting.next()) {
        (Some(index), None) => SizeMatch::One(index),
        (Some(_), Some(_)) => SizeMatch::Ambiguous,
        (None, _) => SizeMatch::None,
    }
}

impl<BackendData: Backend> AnvilState<BackendData> {
    /// The output `id`'s pen or touch device points at: the one assigned in
    /// `[input_mapping]` if connected, else the only one of its physical size.
    fn device_output(&self, id: &str) -> Option<&Output> {
        let device = self.absolute_devices.get(id)?;
        let assigned = device
            .name
            .as_ref()
            .and_then(|name| self.config.input_mapping.get(name))
            .and_then(|target| self.space.outputs().find(|o| o.name() == *target));
        if assigned.is_some() {
            return assigned;
        }

        let sizes = self.space.outputs().map(|output| {
            let size = output.physical_properties().size;
            (size.w, size.h)
        });
        match match_by_size(device.size?, sizes) {
            SizeMatch::One(index) => self.space.outputs().nth(index),
            SizeMatch::Ambiguous => {
                if !device.warned.replace(true) {
                    warn!(
                        device = device.name.as_deref().unwrap_or(id),
                        "Several monitors fit this pen/touch device; assign one in [input_mapping]"
                    );
                }
                None
            }
            SizeMatch::None => None,
        }
    }

    /// Where an absolute event of a touch or tablet device lands: on the
    /// device's own output ([`Self::device_output`]), else on the laptop
    /// panel, else on the first output.
    pub(super) fn touch_location_transformed<B: InputBackend, E: AbsolutePositionEvent<B>>(
        &self,
        evt: &E,
    ) -> Option<Point<f64, Logical>> {
        let output = self
            .device_output(&evt.device().id())
            .or_else(|| {
                self.space
                    .outputs()
                    .find(|output| output.name().starts_with("eDP"))
            })
            .or_else(|| self.space.outputs().next());

        let output = output?;
        let output_geometry = self.space.output_geometry(output)?;

        let transform = output.current_transform();
        let size = transform.invert().transform_size(output_geometry.size);
        Some(
            transform.transform_point_in(evt.position_transformed(size), &size.to_f64())
                + output_geometry.loc.to_f64(),
        )
    }

    pub(super) fn on_touch_down<B: InputBackend>(&mut self, evt: B::TouchDownEvent) {
        let Some(handle) = self.seat.get_touch() else {
            return;
        };

        let Some(touch_location) = self.touch_location_transformed(&evt) else {
            return;
        };

        let serial = SCOUNTER.next_serial();
        self.update_keyboard_focus(touch_location, serial);

        let under = self.surface_under(touch_location);
        handle.down(
            self,
            under,
            &DownEvent {
                slot: evt.slot(),
                location: touch_location,
                serial,
                time: evt.time(),
            },
        );
    }

    pub(super) fn on_touch_up<B: InputBackend>(&mut self, evt: B::TouchUpEvent) {
        let Some(handle) = self.seat.get_touch() else {
            return;
        };
        let serial = SCOUNTER.next_serial();
        handle.up(
            self,
            &UpEvent {
                slot: evt.slot(),
                serial,
                time: evt.time(),
            },
        )
    }

    pub(super) fn on_touch_motion<B: InputBackend>(&mut self, evt: B::TouchMotionEvent) {
        let Some(handle) = self.seat.get_touch() else {
            return;
        };
        let Some(touch_location) = self.touch_location_transformed(&evt) else {
            return;
        };

        let under = self.surface_under(touch_location);
        handle.motion(
            self,
            under,
            &smithay::input::touch::MotionEvent {
                slot: evt.slot(),
                location: touch_location,
                time: evt.time(),
            },
        );
    }

    pub(super) fn on_touch_frame<B: InputBackend>(&mut self, _evt: B::TouchFrameEvent) {
        let Some(handle) = self.seat.get_touch() else {
            return;
        };
        handle.frame(self);
    }

    pub(super) fn on_touch_cancel<B: InputBackend>(&mut self, _evt: B::TouchCancelEvent) {
        let Some(handle) = self.seat.get_touch() else {
            return;
        };
        handle.cancel(self);
    }
}

#[cfg(test)]
mod tests {
    use super::{SizeMatch, match_by_size};

    const DESKTOP: (i32, i32) = (600, 340);
    const PEN_DISPLAY: (i32, i32) = (290, 170);

    #[test]
    fn pen_display_maps_to_its_own_output() {
        let outputs = [DESKTOP, DESKTOP, PEN_DISPLAY];
        // Pen and touch layer of a Huion Kamvas 13.
        assert_eq!(match_by_size((293.0, 165.0), outputs), SizeMatch::One(2));
        assert_eq!(match_by_size((309.0, 174.0), outputs), SizeMatch::One(2));
    }

    #[test]
    fn device_without_a_fitting_output_matches_none() {
        let outputs = [DESKTOP, PEN_DISPLAY, (0, 0)];
        assert_eq!(match_by_size((216.0, 135.0), outputs), SizeMatch::None);
    }

    #[test]
    fn several_fitting_outputs_are_not_guessed_between() {
        let outputs = [PEN_DISPLAY, (300, 170)];
        assert_eq!(match_by_size((293.0, 165.0), outputs), SizeMatch::Ambiguous);
    }
}

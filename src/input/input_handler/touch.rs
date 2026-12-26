use super::*;
use crate::config::Rotation;

/// How far (relative, per side) a device's active area may differ from an
/// output's physical size to still count as built into it. EDIDs often round
/// to whole centimetres, and a touch layer can reach past the panel.
const SIZE_TOLERANCE: f64 = 0.1;

/// A connected pen or touch device.
#[derive(Debug)]
pub(crate) struct AbsoluteDevice {
    /// Its key in the config's `[input_devices]`.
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

/// Turns positions clockwise by `rotation`.
fn input_transform(rotation: Rotation) -> Transform {
    match rotation {
        Rotation::None => Transform::Normal,
        Rotation::Quarter => Transform::_90,
        Rotation::Half => Transform::_180,
        Rotation::ThreeQuarters => Transform::_270,
    }
}

#[cfg(feature = "udev")]
fn turn_vector(transform: Transform, (x, y): (f64, f64)) -> (f64, f64) {
    let turned = transform.transform_point_in(Point::<f64, Logical>::from((x, y)), &(0.0, 0.0).into());
    (turned.x, turned.y)
}

impl<BackendData: Backend> AnvilState<BackendData> {
    /// The output `id`'s pen or touch device points at: the one assigned in
    /// `[input_devices]` if connected, else the only one of its physical size.
    fn device_output(&self, id: &str) -> Option<&Output> {
        let device = self.absolute_devices.get(id)?;
        let assigned = device
            .name
            .as_ref()
            .and_then(|name| self.config.input_devices.get(name)?.output.as_ref())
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
                        "Several monitors fit this pen/touch device; assign one in [input_devices]"
                    );
                }
                None
            }
            SizeMatch::None => None,
        }
    }

    /// The output an absolute device's events land on: its own
    /// ([`Self::device_output`]), else the laptop panel, else the first one.
    fn absolute_output(&self, id: &str) -> Option<&Output> {
        self.device_output(id)
            .or_else(|| {
                self.space
                    .outputs()
                    .find(|output| output.name().starts_with("eDP"))
            })
            .or_else(|| self.space.outputs().next())
    }

    /// How far a device's input is turned relative to the panel it points at.
    fn device_rotation(&self, id: &str) -> Transform {
        let rotation = self
            .absolute_devices
            .get(id)
            .and_then(|device| device.name.as_ref())
            .and_then(|name| self.config.input_devices.get(name))
            .map(|settings| settings.rotation)
            .unwrap_or_default();
        input_transform(rotation)
    }

    /// Where an absolute event of a touch or tablet device lands on its
    /// output, following the output's rotation and the device's own.
    pub(super) fn touch_location_transformed<B: InputBackend, E: AbsolutePositionEvent<B>>(
        &self,
        evt: &E,
    ) -> Option<Point<f64, Logical>> {
        let id = evt.device().id();
        let output = self.absolute_output(&id)?;
        let geometry = self.space.output_geometry(output)?;

        let on_output = output.current_transform();
        let panel = on_output.invert().transform_size(geometry.size);
        let on_panel = self.device_rotation(&id);
        let device = on_panel.invert().transform_size(panel);

        let position = evt.position_transformed(device);
        let position = on_panel.transform_point_in(position, &device.to_f64());
        let position = on_output.transform_point_in(position, &panel.to_f64());
        Some(position + geometry.loc.to_f64())
    }

    /// A pen's tilt, turned the same way as its position.
    #[cfg(feature = "udev")]
    pub(super) fn tilt_transformed(&self, id: &str, tilt: (f64, f64)) -> (f64, f64) {
        let on_output = self
            .absolute_output(id)
            .map_or(Transform::Normal, Output::current_transform);
        turn_vector(on_output, turn_vector(self.device_rotation(id), tilt))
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
    use super::{SizeMatch, input_transform, match_by_size, turn_vector};
    use crate::{config::Rotation, keybindings::output_transform};
    use smithay::utils::{Logical, Point, Size};

    #[test]
    fn input_turns_clockwise() {
        let size: Size<f64, Logical> = (1920.0, 1080.0).into();
        let corner = |rotation| {
            let top_left = Point::from((0.0, 0.0));
            let turned = input_transform(rotation).transform_point_in(top_left, &size);
            (turned.x, turned.y)
        };
        assert_eq!(corner(Rotation::Quarter), (1080.0, 0.0));
        assert_eq!(corner(Rotation::Half), (1920.0, 1080.0));
        assert_eq!(corner(Rotation::ThreeQuarters), (0.0, 1920.0));
        let quarter = input_transform(Rotation::Quarter);
        assert_eq!(turn_vector(quarter, (0.0, -30.0)), (30.0, 0.0));
    }

    /// With the picture turned clockwise, its top left corner is at the
    /// panel's top right, so that is where the pen has to be to hit it.
    #[test]
    fn input_follows_the_picture() {
        let panel: Size<f64, Logical> = (1920.0, 1080.0).into();
        let pen = Point::from((1920.0, 0.0));
        let hit = output_transform(Rotation::Quarter).transform_point_in(pen, &panel);
        assert_eq!((hit.x, hit.y), (0.0, 0.0));
    }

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

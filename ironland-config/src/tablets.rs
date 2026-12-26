//! Naming and listing pen and touch devices, so one can be assigned to a
//! monitor in `[input_mapping]`.
//!
//! A pen display shows up as several input devices (pen, touch, buttons),
//! each with its own suffix on the name. They share the HID name, which is
//! what the config uses, so one entry covers the whole tablet.

use std::{collections::BTreeMap, fs, path::Path};

/// A connected device that points at absolute positions.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Tablet {
    /// The key for `[input_mapping]`.
    pub name: String,
    pub pen: bool,
    pub touch: bool,
}

/// The name `[input_mapping]` uses for an event device (`"event5"`): its HID
/// name, or its own name if it isn't a HID device.
pub fn hardware_name(event: &str) -> Option<String> {
    hardware_name_in(Path::new("/sys/class/input"), event)
}

fn hardware_name_in(input: &Path, event: &str) -> Option<String> {
    let device = input.join(event).join("device");
    let hid = fs::read_to_string(device.join("device/uevent"))
        .ok()
        .and_then(|uevent| {
            uevent
                .lines()
                .find_map(|line| line.strip_prefix("HID_NAME=").map(str::to_owned))
        });
    hid.or_else(|| fs::read_to_string(device.join("name")).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The pen and touch devices connected now, one entry per name, sorted.
pub fn detect() -> Vec<Tablet> {
    detect_in(Path::new("/sys/class/input"), Path::new("/run/udev/data"))
}

fn detect_in(input: &Path, udev: &Path) -> Vec<Tablet> {
    let mut found: BTreeMap<String, Tablet> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(input) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(event) = file_name.to_str().filter(|n| n.starts_with("event")) else {
            continue;
        };
        let Ok(number) = fs::read_to_string(entry.path().join("dev")) else {
            continue;
        };
        let Ok(properties) = fs::read_to_string(udev.join(format!("c{}", number.trim()))) else {
            continue;
        };
        let has = |key: &str| properties.lines().any(|l| l == format!("E:{key}=1"));
        let pen = has("ID_INPUT_TABLET") && !has("ID_INPUT_TABLET_PAD");
        let touch = has("ID_INPUT_TOUCHSCREEN");
        if !pen && !touch {
            continue;
        }
        let Some(name) = hardware_name_in(input, event) else {
            continue;
        };
        let tablet = found.entry(name.clone()).or_insert(Tablet {
            name,
            pen: false,
            touch: false,
        });
        tablet.pen |= pen;
        tablet.touch |= touch;
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(root: &Path, event: &str, dev: &str, name: &str, hid: Option<&str>, udev: &str) {
        let device = root.join("input").join(event).join("device");
        fs::create_dir_all(device.join("device")).unwrap();
        fs::write(device.join("name"), format!("{name}\n")).unwrap();
        fs::write(root.join("input").join(event).join("dev"), format!("{dev}\n")).unwrap();
        if let Some(hid) = hid {
            let uevent = format!("DRIVER=uclogic\nHID_NAME={hid}\nHID_UNIQ=\n");
            fs::write(device.join("device/uevent"), uevent).unwrap();
        }
        fs::create_dir_all(root.join("udev")).unwrap();
        fs::write(root.join("udev").join(format!("c{dev}")), udev).unwrap();
    }

    #[test]
    fn parts_of_one_tablet_are_one_entry() {
        let root = std::env::temp_dir().join(format!("ironland-tablets-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let hid = Some("Huion GS1331");
        device(&root, "event1", "13:1", "Huion GS1331 Pen", hid, "E:ID_INPUT_TABLET=1\n");
        device(&root, "event2", "13:2", "Huion GS1331", hid, "E:ID_INPUT_TOUCHSCREEN=1\n");
        let pad = "E:ID_INPUT_TABLET=1\nE:ID_INPUT_TABLET_PAD=1\n";
        device(&root, "event3", "13:3", "Lone Pad", None, pad);
        device(&root, "event4", "13:4", "Mouse", None, "E:ID_INPUT_MOUSE=1\n");
        device(&root, "event5", "13:5", "Panel", None, "E:ID_INPUT_TOUCHSCREEN=1\n");

        let tablet = |name: &str, pen, touch| Tablet {
            name: name.into(),
            pen,
            touch,
        };
        assert_eq!(
            detect_in(&root.join("input"), &root.join("udev")),
            [tablet("Huion GS1331", true, true), tablet("Panel", false, true)]
        );
        fs::remove_dir_all(root).unwrap();
    }
}

//! Listing the monitors connected right now, by running `wayland-info`
//! against the running compositor and reading its `wl_output` sections.

/// A monitor detected live via `wayland-info`. Refresh rates are in
/// millihertz, matching the Wayland protocol and the config file. Width and
/// height are logical (the current mode divided by the output scale).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DetectedOutput {
    pub name: String,
    pub make: String,
    pub model: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: i32,
    pub current_refresh: i32,
    pub refresh_rates: Vec<i32>,
    /// Whether the picture is turned by 90° or 270°, i.e. `width` and
    /// `height` are the panel's the other way round.
    pub sideways: bool,
}

impl DetectedOutput {
    /// "DP-1 — Dell U2412M — 1920×1200", or without make/model if the
    /// monitor reports neither.
    pub fn description(&self) -> String {
        if self.make.is_empty() && self.model.is_empty() {
            format!("{} — {}×{}", self.name, self.width, self.height)
        } else {
            format!(
                "{} — {} {} — {}×{}",
                self.name, self.make, self.model, self.width, self.height
            )
        }
    }
}

/// Runs `wayland-info` and returns the connected monitors, sorted by
/// connector name.
pub fn detect() -> Result<Vec<DetectedOutput>, String> {
    let output = std::process::Command::new("wayland-info")
        .output()
        .map_err(|err| format!("running wayland-info: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "wayland-info exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let outputs = parse_wayland_info(&String::from_utf8_lossy(&output.stdout));
    if outputs.is_empty() {
        return Err("wayland-info reported no monitors".to_string());
    }
    Ok(outputs)
}

struct DetectedMode {
    width: i32,
    height: i32,
    refresh: i32,
    current: bool,
    preferred: bool,
}

/// Extracts the `wl_output` sections of `wayland-info`'s output.
pub fn parse_wayland_info(data: &str) -> Vec<DetectedOutput> {
    let mut outputs = Vec::new();
    let mut current: Option<DetectedOutput> = None;
    let mut modes: Vec<DetectedMode> = Vec::new();

    let finish = |current: &mut Option<DetectedOutput>,
                  modes: &mut Vec<DetectedMode>,
                  outputs: &mut Vec<DetectedOutput>| {
        let Some(mut out) = current.take() else {
            modes.clear();
            return;
        };
        if out.name.is_empty() {
            modes.clear();
            return;
        }
        if out.scale < 1 {
            out.scale = 1;
        }
        let chosen = modes
            .iter()
            .position(|m| m.current)
            .or_else(|| modes.iter().position(|m| m.preferred))
            .or(if modes.is_empty() { None } else { Some(0) });
        if let Some(i) = chosen {
            let mode = &modes[i];
            out.width = mode.width / out.scale;
            out.height = mode.height / out.scale;
            if out.sideways {
                std::mem::swap(&mut out.width, &mut out.height);
            }
            out.current_refresh = mode.refresh;
            let mut rates: Vec<i32> = modes
                .iter()
                .filter(|m| m.width == mode.width && m.height == mode.height)
                .map(|m| m.refresh)
                .collect();
            rates.sort_unstable();
            rates.dedup();
            out.refresh_rates = rates;
        }
        if out.width <= 0 {
            out.width = 1920;
            out.height = 1080;
        }
        outputs.push(out);
        modes.clear();
    };

    for line in data.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("interface: '") {
            finish(&mut current, &mut modes, &mut outputs);
            if let Some(end) = rest.find('\'')
                && rest[..end].starts_with("wl_output")
            {
                current = Some(DetectedOutput {
                    name: String::new(),
                    make: String::new(),
                    model: String::new(),
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    scale: 1,
                    current_refresh: 0,
                    refresh_rates: Vec::new(),
                    sideways: false,
                });
            }
            continue;
        }
        let Some(out) = current.as_mut() else {
            continue;
        };

        if let Some(rest) = trimmed.strip_prefix("x: ") {
            if let Some((x, rest)) = rest.split_once(", y: ")
                && let Some((y, rest)) = rest.split_once(", scale: ")
            {
                out.x = x.trim().parse().unwrap_or(0);
                out.y = y.trim().parse().unwrap_or(0);
                out.scale = rest.trim().trim_end_matches(',').parse().unwrap_or(1);
            }
        } else if let Some(rest) = trimmed.strip_prefix("make: '") {
            if let Some((make, rest)) = rest.split_once("', model: '") {
                out.make = make.to_string();
                out.model = match rest.find('\'') {
                    Some(end) => rest[..end].to_string(),
                    None => rest.trim_end_matches(',').to_string(),
                };
            }
        } else if line.starts_with(char::is_whitespace)
            && !line.starts_with("\t\t")
            && let Some(rest) = trimmed.strip_prefix("name: ")
        {
            out.name = rest.trim().trim_matches('\'').to_string();
        }
        if let Some((_, transform)) = trimmed.split_once("output_transform: ") {
            out.sideways = transform.contains("90") || transform.contains("270");
        }
        if let Some(rest) = trimmed.strip_prefix("width: ") {
            if let Some((width, rest)) = rest.split_once(" px, height: ")
                && let Some((height, rest)) = rest.split_once(" px, refresh: ")
                && let Some(hz) = rest.split_whitespace().next()
            {
                let width: i32 = width.trim().parse().unwrap_or(0);
                let height: i32 = height.trim().parse().unwrap_or(0);
                let hz: f64 = hz.parse().unwrap_or(0.0);
                modes.push(DetectedMode {
                    width,
                    height,
                    refresh: (hz * 1000.0).round() as i32,
                    current: false,
                    preferred: false,
                });
            }
        } else if trimmed.contains("flags:")
            && let Some(last) = modes.last_mut()
        {
            last.current = trimmed.contains("current");
            last.preferred = trimmed.contains("preferred");
        }
    }
    finish(&mut current, &mut modes, &mut outputs);
    outputs.sort_by(|a, b| a.name.cmp(&b.name));
    outputs
}

/// "60 Hz", or "59.950 Hz" for a rate that isn't a whole number of hertz.
pub fn format_refresh(rate_mhz: i32) -> String {
    if rate_mhz % 1000 == 0 {
        format!("{} Hz", rate_mhz / 1000)
    } else {
        format!("{:.3} Hz", f64::from(rate_mhz) / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_output_with_its_rates_at_the_current_resolution() {
        let data = "interface: 'wl_output', version: 4, name: 8
\tx: -1920, y: 0, scale: 1,
\tmake: 'Dell', model: 'U2412M',
\tmode:
\t\twidth: 1920 px, height: 1200 px, refresh: 59.950 Hz,
\t\tflags: current preferred
\tmode:
\t\twidth: 1920 px, height: 1200 px, refresh: 74.997 Hz,
\t\tflags: none
\tmode:
\t\twidth: 1280 px, height: 720 px, refresh: 60.000 Hz,
\t\tflags: none
\tname: 'DP-1'
interface: 'wl_seat', version: 8, name: 9
";
        assert_eq!(
            parse_wayland_info(data),
            vec![DetectedOutput {
                name: "DP-1".into(),
                make: "Dell".into(),
                model: "U2412M".into(),
                x: -1920,
                y: 0,
                width: 1920,
                height: 1200,
                scale: 1,
                current_refresh: 59_950,
                refresh_rates: vec![59_950, 74_997],
                sideways: false,
            }]
        );
    }

    #[test]
    fn a_turned_monitor_has_its_sides_swapped() {
        let data = "interface: 'wl_output', version: 4, name: 8
\tx: 0, y: 0, scale: 1,
\tphysical_width: 290 mm, physical_height: 170 mm,
\tmake: 'HAT', model: 'Kamvas 13',
\tsubpixel_orientation: unknown, output_transform: 270°,
\tmode:
\t\twidth: 1920 px, height: 1080 px, refresh: 60.000 Hz,
\t\tflags: current preferred
\tname: 'HDMI-A-1'
";
        let output = &parse_wayland_info(data)[0];
        assert!(output.sideways);
        assert_eq!((output.width, output.height), (1080, 1920));
    }

    #[test]
    fn formats_whole_and_fractional_rates() {
        assert_eq!(format_refresh(60_000), "60 Hz");
        assert_eq!(format_refresh(59_950), "59.950 Hz");
    }
}

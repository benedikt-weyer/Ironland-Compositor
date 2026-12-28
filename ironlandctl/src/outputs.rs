//! The `outputs` subcommand: the `[outputs.*]` table, keyed by connector
//! name, plus `detect` (shells out to `wayland-info`, same as the settings
//! GUI, to list currently connected monitors).

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use ironland_config::{Config, OutputPosition, OutputSettings, Rotation};
use toml_edit::{DocumentMut, Item, Table, value};

#[derive(Debug, Subcommand)]
pub enum OutputsCommand {
    /// List every configured monitor.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Print one monitor's settings.
    Get { name: String },
    /// Change a monitor's settings.
    Set {
        /// Connector name, e.g. "eDP-1" or "HDMI-A-1".
        name: String,
        #[command(flatten)]
        args: SetArgs,
    },
    /// Place several monitors at exact logical positions in one step.
    Arrange {
        /// e.g. "DP-1=0,0" "HDMI-A-1=2560,360"
        #[arg(required = true, value_name = "CONNECTOR=X,Y")]
        positions: Vec<Placement>,
    },
    /// Put every monitor back to automatic placement, refresh rate and
    /// rotation. Keeps which one is primary and which have their own
    /// workspaces.
    Reset,
    /// Forget a monitor's settings, reverting it to auto-placed/extended.
    Remove { name: String },
    /// List currently connected monitors (via `wayland-info`).
    Detect {
        #[arg(long)]
        json: bool,
    },
}

/// A monitor and the logical position to put it at.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

impl std::str::FromStr for Placement {
    type Err = String;

    fn from_str(spec: &str) -> Result<Self, String> {
        let parse = || {
            let (name, position) = spec.rsplit_once('=')?;
            let (x, y) = position.split_once(',')?;
            Some(Placement {
                name: Some(name.trim()).filter(|n| !n.is_empty())?.to_string(),
                x: x.trim().parse().ok()?,
                y: y.trim().parse().ok()?,
            })
        };
        parse().ok_or_else(|| format!("expected CONNECTOR=X,Y, got {spec:?}"))
    }
}

#[derive(Debug, Args)]
#[command(next_help_heading = "Monitor settings")]
pub struct SetArgs {
    /// Mark this the primary monitor.
    #[arg(long, conflicts_with = "no_primary")]
    pub primary: bool,
    /// Clear the primary flag.
    #[arg(long)]
    pub no_primary: bool,

    /// Requested refresh rate in Hz, e.g. 144 or 59.94.
    #[arg(long, value_name = "HZ", conflicts_with_all = ["refresh_mhz", "auto_refresh"])]
    pub refresh_hz: Option<f64>,
    /// Requested refresh rate in millihertz (matches the config file's own
    /// unit), e.g. 144000.
    #[arg(long, value_name = "MHZ", conflicts_with_all = ["refresh_hz", "auto_refresh"])]
    pub refresh_mhz: Option<i32>,
    /// Let the compositor pick the refresh rate automatically.
    #[arg(long)]
    pub auto_refresh: bool,

    /// Turn the picture clockwise by 0, 90, 180 or 270 degrees.
    #[arg(long, value_name = "DEGREES")]
    pub rotation: Option<Rotation>,

    /// Keep this monitor on its workspace when the others switch, and switch
    /// it on its own (only matters while workspaces.mode is "combined").
    #[arg(long, conflicts_with = "attach_workspaces")]
    pub detach_workspaces: bool,
    /// Switch this monitor's workspaces together with the others again.
    #[arg(long)]
    pub attach_workspaces: bool,

    /// Duplicate ("mirror") another output instead of extending the desktop.
    #[arg(long, value_name = "CONNECTOR", conflicts_with_all = ["right_of", "left_of", "above", "below", "x", "auto_position"])]
    pub mirror_of: Option<String>,
    /// Place this output to the right of another one.
    #[arg(long, value_name = "CONNECTOR", conflicts_with_all = ["left_of", "above", "below", "mirror_of", "x", "auto_position"])]
    pub right_of: Option<String>,
    /// Place this output to the left of another one.
    #[arg(long, value_name = "CONNECTOR", conflicts_with_all = ["right_of", "above", "below", "mirror_of", "x", "auto_position"])]
    pub left_of: Option<String>,
    /// Place this output above another one.
    #[arg(long, value_name = "CONNECTOR", conflicts_with_all = ["right_of", "left_of", "below", "mirror_of", "x", "auto_position"])]
    pub above: Option<String>,
    /// Place this output below another one.
    #[arg(long, value_name = "CONNECTOR", conflicts_with_all = ["right_of", "left_of", "above", "mirror_of", "x", "auto_position"])]
    pub below: Option<String>,
    /// Place this output at an exact logical position (needs --y too).
    #[arg(long, requires = "y", allow_negative_numbers = true, conflicts_with_all = ["right_of", "left_of", "above", "below", "mirror_of", "auto_position"])]
    pub x: Option<i32>,
    /// Paired with --x.
    #[arg(long, requires = "x", allow_negative_numbers = true)]
    pub y: Option<i32>,
    /// Clear any position/mirror override, reverting to auto-placement.
    #[arg(long, conflicts_with_all = ["right_of", "left_of", "above", "below", "mirror_of", "x"])]
    pub auto_position: bool,
}

fn outputs_table(doc: &mut DocumentMut) -> &mut Table {
    if !doc.contains_key("outputs") {
        doc.insert("outputs", Item::Table(Table::new()));
    }
    doc["outputs"]
        .as_table_mut()
        .expect("config.toml has a non-table [outputs]")
}

pub fn list(config: &Config, json: bool) {
    let mut names: Vec<&String> = config.outputs.keys().collect();
    names.sort();

    if json {
        let map: serde_json::Map<_, _> = names
            .iter()
            .map(|n| ((*n).clone(), settings_json(&config.outputs[*n])))
            .collect();
        println!("{}", serde_json::Value::Object(map));
        return;
    }

    if names.is_empty() {
        println!("No monitors configured; all are auto-placed and extended.");
        return;
    }
    for name in names {
        println!("{name}: {}", describe(&config.outputs[name]));
    }
}

pub fn get(config: &Config, name: &str) -> String {
    match config.outputs.get(name) {
        Some(settings) => describe(settings),
        None => "auto-placed, extended, not primary (no override configured)".to_string(),
    }
}

fn describe(settings: &OutputSettings) -> String {
    let mut parts = Vec::new();
    if settings.primary {
        parts.push("primary".to_string());
    }
    match settings.refresh_rate {
        Some(mhz) => parts.push(format!("refresh={:.3}Hz", f64::from(mhz) / 1000.0)),
        None => parts.push("refresh=auto".to_string()),
    }
    if settings.rotation != Rotation::None {
        parts.push(format!("rotated {}°", settings.rotation.degrees()));
    }
    if settings.detached_workspaces {
        parts.push("own workspaces".to_string());
    }
    if let Some(target) = &settings.mirror_of {
        parts.push(format!("mirrors {target}"));
    } else {
        match &settings.position {
            None => parts.push("position=auto".to_string()),
            Some(OutputPosition::RightOf { right_of }) => {
                parts.push(format!("right of {right_of}"))
            }
            Some(OutputPosition::LeftOf { left_of }) => parts.push(format!("left of {left_of}")),
            Some(OutputPosition::Above { above }) => parts.push(format!("above {above}")),
            Some(OutputPosition::Below { below }) => parts.push(format!("below {below}")),
            Some(OutputPosition::Absolute { x, y }) => parts.push(format!("at ({x}, {y})")),
        }
    }
    parts.join(", ")
}

fn settings_json(settings: &OutputSettings) -> serde_json::Value {
    serde_json::to_value(settings).unwrap_or(serde_json::Value::Null)
}

fn output_table<'a>(doc: &'a mut DocumentMut, name: &str) -> &'a mut Table {
    let table = outputs_table(doc);
    if !table.contains_key(name) {
        table.insert(name, Item::Table(Table::new()));
    }
    table[name]
        .as_table_mut()
        .expect("config.toml has a non-table [outputs.<name>]")
}

fn set_absolute(out: &mut Table, x: i32, y: i32) {
    out.remove("mirror_of");
    let mut pos = Table::new();
    pos.insert("x", value(i64::from(x)));
    pos.insert("y", value(i64::from(y)));
    pos.set_implicit(false);
    out["position"] = Item::Table(pos);
}

pub fn arrange(doc: &mut DocumentMut, positions: &[Placement]) {
    for Placement { name, x, y } in positions {
        set_absolute(output_table(doc, name), *x, *y);
    }
}

pub fn set(doc: &mut DocumentMut, name: &str, args: &SetArgs) -> Result<()> {
    let targets = [&args.mirror_of, &args.right_of, &args.left_of, &args.above, &args.below];
    for target in targets.into_iter().flatten() {
        if target.trim().is_empty() {
            bail!("which monitor should {name} be placed relative to? Got an empty name");
        }
        if target == name {
            bail!("{name} can't be placed relative to itself");
        }
    }

    let out = output_table(doc, name);

    if args.primary {
        out["primary"] = value(true);
    } else if args.no_primary {
        out.remove("primary");
    }

    if args.auto_refresh {
        out.remove("refresh_rate");
    } else if let Some(mhz) = args.refresh_mhz {
        out["refresh_rate"] = value(i64::from(mhz));
    } else if let Some(hz) = args.refresh_hz {
        if hz <= 0.0 {
            bail!("refresh rate must be positive, got {hz}");
        }
        out["refresh_rate"] = value((hz * 1000.0).round() as i64);
    }

    match args.rotation {
        Some(Rotation::None) => {
            out.remove("rotation");
        }
        Some(rotation) => out["rotation"] = value(i64::from(rotation.degrees())),
        None => {}
    }

    if args.detach_workspaces {
        out["detached_workspaces"] = value(true);
    } else if args.attach_workspaces {
        out.remove("detached_workspaces");
    }

    if args.auto_position {
        out.remove("mirror_of");
        out.remove("position");
    } else if let Some(target) = &args.mirror_of {
        out.remove("position");
        out["mirror_of"] = value(target.as_str());
    } else if let Some(target) = &args.right_of {
        out.remove("mirror_of");
        out["position"] = position_table("right_of", target);
    } else if let Some(target) = &args.left_of {
        out.remove("mirror_of");
        out["position"] = position_table("left_of", target);
    } else if let Some(target) = &args.above {
        out.remove("mirror_of");
        out["position"] = position_table("above", target);
    } else if let Some(target) = &args.below {
        out.remove("mirror_of");
        out["position"] = position_table("below", target);
    } else if let (Some(x), Some(y)) = (args.x, args.y) {
        set_absolute(out, x, y);
    }

    Ok(())
}

fn position_table(key: &str, target: &str) -> Item {
    let mut pos = Table::new();
    pos.insert(key, value(target));
    pos.set_implicit(false);
    Item::Table(pos)
}

pub fn remove(doc: &mut DocumentMut, name: &str) {
    outputs_table(doc).remove(name);
}

pub use ironland_config::detect::{detect, format_refresh};

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct SetCli {
        #[command(flatten)]
        args: SetArgs,
    }

    fn set_with(doc: &mut DocumentMut, name: &str, args: &[&str]) -> Result<()> {
        let cli = SetCli::parse_from(["set"].iter().chain(args));
        set(doc, name, &cli.args)
    }

    #[test]
    fn relative_placement_needs_another_monitor() {
        let mut doc = DocumentMut::new();
        assert!(set_with(&mut doc, "HDMI-A-1", &["--left-of", ""]).is_err());
        assert!(set_with(&mut doc, "HDMI-A-1", &["--left-of", "HDMI-A-1"]).is_err());
        assert!(doc.is_empty());
        set_with(&mut doc, "HDMI-A-1", &["--left-of", "DP-2"]).unwrap();
        let config = Config::from_toml(&doc.to_string()).unwrap();
        assert_eq!(get(&config, "HDMI-A-1"), "refresh=auto, left of DP-2");
    }

    #[test]
    fn arrange_replaces_the_placement_of_each_named_monitor_only() {
        let mut doc = DocumentMut::new();
        set_with(&mut doc, "DP-3", &["--right-of", "DP-2"]).unwrap();
        set_with(&mut doc, "HDMI-A-1", &["--mirror-of", "DP-2", "--rotation", "180"]).unwrap();
        arrange(&mut doc, &["DP-2=0,0".parse().unwrap(), "HDMI-A-1=-1920,360".parse().unwrap()]);
        let config = Config::from_toml(&doc.to_string()).unwrap();
        assert_eq!(get(&config, "DP-2"), "refresh=auto, at (0, 0)");
        assert_eq!(get(&config, "DP-3"), "refresh=auto, right of DP-2");
        assert_eq!(get(&config, "HDMI-A-1"), "refresh=auto, rotated 180°, at (-1920, 360)");
    }

    #[test]
    fn a_monitor_can_be_detached_from_the_shared_workspaces_and_attached_again() {
        let mut doc = DocumentMut::new();
        set_with(&mut doc, "DP-3", &["--detach-workspaces"]).unwrap();
        // An unrelated edit leaves it alone.
        set_with(&mut doc, "DP-3", &["--primary"]).unwrap();
        let config = Config::from_toml(&doc.to_string()).unwrap();
        assert!(config.output_settings("DP-3").detached_workspaces);
        assert_eq!(get(&config, "DP-3"), "primary, refresh=auto, own workspaces, position=auto");

        set_with(&mut doc, "DP-3", &["--attach-workspaces"]).unwrap();
        let config = Config::from_toml(&doc.to_string()).unwrap();
        assert!(!config.output_settings("DP-3").detached_workspaces);
    }

    #[test]
    fn malformed_placements_are_rejected() {
        for spec in ["DP-1", "DP-1=5", "=0,0", "DP-1=a,b"] {
            assert!(spec.parse::<Placement>().is_err(), "{spec}");
        }
    }
}

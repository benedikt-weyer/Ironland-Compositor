//! The `tablets` subcommand: per-device settings of pen and touch devices
//! (the `[input_devices]` table).

use clap::{Args, Subcommand};
use ironland_config::{
    Config, InputDeviceSettings, Rotation, edit::ensure_table, tablets::Tablet,
};
use toml_edit::{DocumentMut, Item, Table, value};

#[derive(Debug, Subcommand)]
pub enum TabletsCommand {
    /// List the configured tablets.
    List {
        #[arg(long)]
        json: bool,
    },
    /// List the pen and touch devices connected now.
    Detect {
        #[arg(long)]
        json: bool,
    },
    /// Change a tablet's settings.
    Set {
        /// Device name as `detect` prints it.
        name: String,
        #[command(flatten)]
        args: SetArgs,
    },
    /// Forget a tablet's settings.
    Unset { name: String },
}

#[derive(Debug, Args)]
#[group(required = true, multiple = true)]
pub struct SetArgs {
    /// Point it at this monitor (connector name, e.g. "HDMI-A-1").
    #[arg(long, value_name = "CONNECTOR", conflicts_with = "auto_output")]
    pub output: Option<String>,
    /// Pick its monitor automatically.
    #[arg(long)]
    pub auto_output: bool,
    /// Turn its input clockwise by 0, 90, 180 or 270 degrees, on top of its
    /// monitor's rotation.
    #[arg(long, value_name = "DEGREES")]
    pub rotation: Option<Rotation>,
}

pub fn list(config: &Config, json: bool) {
    if json {
        println!("{}", serde_json::json!(config.input_devices));
    } else if config.input_devices.is_empty() {
        println!("No tablets configured; monitors are picked automatically.");
    } else {
        for (name, settings) in &config.input_devices {
            let output = settings.output.as_deref().unwrap_or("automatic");
            println!("{name}: {output}, rotated {}°", settings.rotation.degrees());
        }
    }
}

pub fn describe(tablet: &Tablet) -> String {
    let kind = match (tablet.pen, tablet.touch) {
        (true, true) => "pen, touch",
        (true, false) => "pen",
        _ => "touch",
    };
    format!("{} ({kind})", tablet.name)
}

/// Applies `args` to `name`'s entry, dropping it once it's all defaults.
pub fn set(doc: &mut DocumentMut, name: &str, args: &SetArgs) {
    let mut settings = Config::from_toml(&doc.to_string())
        .map(|config| config.input_device_settings(name))
        .unwrap_or_default();
    if args.auto_output {
        settings.output = None;
    } else if let Some(output) = &args.output {
        settings.output = Some(output.clone());
    }
    if let Some(rotation) = args.rotation {
        settings.rotation = rotation;
    }
    if settings == InputDeviceSettings::default() {
        return unset(doc, name);
    }

    let mut device = Table::new();
    if let Some(output) = &settings.output {
        device["output"] = value(output.as_str());
    }
    if settings.rotation != Rotation::None {
        device["rotation"] = value(i64::from(settings.rotation.degrees()));
    }
    let devices = ensure_table(doc, "input_devices");
    devices.set_implicit(true);
    devices[name] = Item::Table(device);
}

pub fn unset(doc: &mut DocumentMut, name: &str) {
    ensure_table(doc, "input_devices").remove(name);
    if doc["input_devices"].as_table().is_some_and(Table::is_empty) {
        doc.remove("input_devices");
    }
}

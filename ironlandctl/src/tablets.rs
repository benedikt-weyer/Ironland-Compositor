//! The `tablets` subcommand: which monitor each pen or touch device points
//! at (the `[input_mapping]` table).

use clap::Subcommand;
use ironland_config::{Config, edit::ensure_table, tablets::Tablet};
use toml_edit::{DocumentMut, value};

#[derive(Debug, Subcommand)]
pub enum TabletsCommand {
    /// List the assigned tablets and their monitors.
    List {
        #[arg(long)]
        json: bool,
    },
    /// List the pen and touch devices connected now.
    Detect {
        #[arg(long)]
        json: bool,
    },
    /// Assign a tablet to a monitor.
    Set {
        /// Device name as `detect` prints it.
        name: String,
        /// Connector name, e.g. "HDMI-A-1".
        output: String,
    },
    /// Remove a tablet's assignment, so its monitor is picked automatically.
    Unset { name: String },
}

pub fn list(config: &Config, json: bool) {
    if json {
        println!("{}", serde_json::json!(config.input_mapping));
    } else if config.input_mapping.is_empty() {
        println!("No tablets assigned; monitors are picked automatically.");
    } else {
        for (name, output) in &config.input_mapping {
            println!("{name}: {output}");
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

pub fn set(doc: &mut DocumentMut, name: &str, output: &str) {
    ensure_table(doc, "input_mapping")[name] = value(output);
}

pub fn unset(doc: &mut DocumentMut, name: &str) {
    ensure_table(doc, "input_mapping").remove(name);
}

//! `ironlandctl session`: helpers for the `[session]` table, i.e. picking
//! which `systemd --user` service the compositor should start as the desktop
//! shell. Shared by the settings GUI and the shell's Nexus page so neither
//! has to know how to enumerate units.

use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum SessionCommand {
    /// List the `systemd --user` services a shell could be started from:
    /// installed unit files plus anything currently loaded (transient units),
    /// sorted, without template units like `foo@.service`.
    Units {
        /// Print a JSON array of unit names instead of one name per line.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(command: &SessionCommand) -> Result<()> {
    match command {
        SessionCommand::Units { json } => {
            let units = list_units()?;
            if *json {
                println!("{}", serde_json::to_string(&units)?);
            } else {
                for unit in units {
                    println!("{unit}");
                }
            }
            Ok(())
        }
    }
}

fn list_units() -> Result<Vec<String>> {
    ironland_config::units::list_user_services().map_err(anyhow::Error::msg)
}

//! Listing the `systemd --user` services a desktop shell could be started
//! from (`[session] shell_unit`).

use std::process::Command;

/// Installed unit files plus anything currently loaded (transient units),
/// sorted and deduplicated, without template units like `foo@.service`.
pub fn list_user_services() -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    // `list-unit-files` knows every installed service (including ones not
    // loaded right now, like a shell that crashed or hasn't started yet);
    // `list-units` additionally covers transient units that have no file.
    for subcommand in ["list-unit-files", "list-units"] {
        let output = Command::new("systemctl")
            .args(["--user", subcommand, "--type=service", "--all"])
            .args(["--no-legend", "--no-pager", "--plain"])
            .output()
            .map_err(|err| format!("failed to run `systemctl --user {subcommand}`: {err}"))?;
        if !output.status.success() {
            return Err(format!(
                "`systemctl --user {subcommand}` failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        names.extend(parse_unit_names(&String::from_utf8_lossy(&output.stdout)));
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Extracts service names from `systemctl ... --no-legend --plain` output:
/// the first column of each line, minus template units (which can't be
/// started without an instance name).
pub fn parse_unit_names(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| name.ends_with(".service") && !name.ends_with("@.service"))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_first_column_and_skips_templates() {
        let output = "\
desktop-shell.service            enabled enabled
dbus-broker.service              static  -
getty@.service                   enabled enabled
pipewire.socket                  enabled enabled
iron-polkit.service loaded active running Polkit authentication agent
";
        assert_eq!(
            parse_unit_names(output),
            vec![
                "desktop-shell.service",
                "dbus-broker.service",
                "iron-polkit.service"
            ]
        );
    }

    #[test]
    fn blank_output_has_no_units() {
        assert!(parse_unit_names("").is_empty());
        assert!(parse_unit_names("\n  \n").is_empty());
    }
}

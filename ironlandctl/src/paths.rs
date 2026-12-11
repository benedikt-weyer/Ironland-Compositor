//! Resolves which file `ironlandctl` reads from and writes to.
//!
//! Reads always go through [`ironland_config::Config::try_load`]/
//! [`ironland_config::AppearanceSettings::load`], which already implement
//! the search-path-plus-defaults merge; a `--config <path>` override is
//! threaded through by pointing `$IRONLAND_COMPOSITOR_CONFIG` at it for the
//! lifetime of the process (the same env var those functions already
//! consult as their highest-priority override), rather than re-implementing
//! that merge here.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Points reads at `path` instead of the normal search path, for the rest of
/// this process. Safe to call once, early in `main`, before any other
/// thread exists.
pub fn apply_read_override(path: &Path) {
    // SAFETY: called once at start-up, before any thread that might read
    // the environment concurrently is spawned.
    unsafe { std::env::set_var("IRONLAND_COMPOSITOR_CONFIG", path) };
}

/// Where a `set`/`unset`/`shortcuts`/`outputs`/`apply` write should land: an
/// explicit `--config` override if given, else the user's own config path
/// (never the system-wide `/etc` file, even if that's what's currently
/// shadowing the user's file for reads - matching the settings GUI, which
/// only ever saves to the user path).
pub fn write_path(explicit: &Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path.clone());
    }
    ironland_config::user_config_path()
        .context("cannot determine a config path: neither $XDG_CONFIG_HOME nor $HOME is set")
}

/// Atomically writes `contents` to `path`, creating its parent directory if
/// needed (see [`ironland_config::edit::write_atomic`]).
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    ironland_config::edit::write_atomic(path, contents).map_err(anyhow::Error::msg)
}

/// Reads `path` as a [`toml_edit::DocumentMut`], defaulting to an empty
/// document if it doesn't exist yet.
pub fn load_doc(path: &Path) -> Result<toml_edit::DocumentMut> {
    ironland_config::edit::load_doc(path).map_err(anyhow::Error::msg)
}

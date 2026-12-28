//! Keeps the compositor's own OOM protection from leaking into the programs
//! it starts.
//!
//! The session's systemd unit gives the compositor a very low
//! `oom_score_adj`, since its death ends the whole session. Children inherit
//! that value, so a terminal opened from a keybinding, and everything run in
//! it, would be protected just as well: when a program in there eats all the
//! memory, the kernel kills harmless ones instead of it. Start every program
//! that isn't part of the session itself with [`spawn_app`].

use std::{
    fs, io,
    process::{Child, Command},
};

use tracing::warn;

/// The `oom_score_adj` started programs get at least: what systemd gives the
/// apps and services of a user session by default.
const APP_OOM_SCORE_ADJ: i32 = 200;

/// Spawns `cmd` and makes it an ordinary candidate for the kernel's OOM
/// killer again.
///
/// Set from here right after the spawn rather than in a `pre_exec` hook: a
/// hook makes std `fork` the compositor with all its memory mappings instead
/// of using `posix_spawn`, which can cost a frame. The child has only just
/// been exec'd at this point, so it has no children of its own yet.
pub fn spawn_app(cmd: &mut Command) -> io::Result<Child> {
    let child = cmd.spawn()?;
    if let Err(err) = raise_oom_score(child.id()) {
        // Also happens for a program that has already exited.
        warn!(pid = child.id(), %err, "Failed to reset the OOM score of a started program");
    }
    Ok(child)
}

/// Raises the `oom_score_adj` of `pid` to [`APP_OOM_SCORE_ADJ`], leaving a
/// higher one alone (raising needs no privileges, lowering does).
fn raise_oom_score(pid: u32) -> io::Result<()> {
    let path = format!("/proc/{pid}/oom_score_adj");
    let current: i32 = fs::read_to_string(&path)?
        .trim()
        .parse()
        .map_err(io::Error::other)?;
    if current < APP_OOM_SCORE_ADJ {
        fs::write(&path, APP_OOM_SCORE_ADJ.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oom_score_adj(pid: impl std::fmt::Display) -> i32 {
        fs::read_to_string(format!("/proc/{pid}/oom_score_adj"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    #[test]
    fn a_started_program_does_not_keep_a_lower_oom_score() {
        let own = oom_score_adj("self");
        let mut child = spawn_app(Command::new("sleep").arg("30")).unwrap();
        let score = oom_score_adj(child.id());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(score, own.max(APP_OOM_SCORE_ADJ));
        assert_eq!(oom_score_adj("self"), own);
    }
}

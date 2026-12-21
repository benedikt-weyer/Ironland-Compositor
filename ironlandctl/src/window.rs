//! `ironlandctl window`: acting on windows through the running compositor
//! (unlike the rest of `ironlandctl`, which edits `config.toml`).
//!
//! `focus --pid` speaks `ironland-window-activation-v1`: the compositor
//! focuses the window of that process or of its closest ancestor that has
//! one. Whether it does depends on `[window_activation]` in the config, and
//! the program it judges is `ironlandctl` itself - with the default
//! `prompt` policy the first call asks the user.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

mod protocol {
    #![allow(
        dead_code,
        non_camel_case_types,
        unused_imports,
        missing_docs,
        clippy::all
    )]
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../protocols/ironland-window-activation-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("../protocols/ironland-window-activation-v1.xml");
}
use protocol::{
    ironland_window_activation_v1::{self as activation, IronlandWindowActivationV1, Outcome},
    ironland_window_activator_v1::IronlandWindowActivatorV1,
};

#[derive(Subcommand)]
pub enum WindowCommand {
    /// Focus the window of a process, or of its closest ancestor process
    /// with a window (so a program's pid finds the terminal it runs in),
    /// switching to its workspace. Exits 0 if focused, 1 if no window was
    /// found, 2 if the compositor refused (see `window_activation.policy`).
    Focus {
        /// The process whose window to focus.
        #[arg(long)]
        pid: i32,
    },
}

pub fn run(command: &WindowCommand) -> Result<()> {
    match command {
        WindowCommand::Focus { pid } => match focus(*pid)? {
            Outcome::Activated => Ok(()),
            Outcome::NotFound => {
                eprintln!("no window found for process {pid} or its parents");
                std::process::exit(1);
            }
            Outcome::Denied => {
                eprintln!(
                    "the compositor refused (window_activation.policy, or denied at the prompt)"
                );
                std::process::exit(2);
            }
        },
    }
}

#[derive(Default)]
struct State {
    outcome: Option<WEnum<Outcome>>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<IronlandWindowActivatorV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &IronlandWindowActivatorV1,
        _: protocol::ironland_window_activator_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<IronlandWindowActivationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &IronlandWindowActivationV1,
        event: activation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let activation::Event::Done { outcome } = event;
        state.outcome = Some(outcome);
    }
}

/// Asks the compositor to focus `pid`'s window and waits for its answer
/// (which, behind a prompt, waits for the user).
pub fn focus(pid: i32) -> Result<Outcome> {
    let conn = Connection::connect_to_env().context("can't connect to the Wayland compositor")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let activator: IronlandWindowActivatorV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
        anyhow::anyhow!("the compositor doesn't offer ironland-window-activation-v1 (not ironland, too old, or this client is sandboxed)")
    })?;
    let request = activator.activate_process(pid, &qh, ());
    let mut state = State::default();
    while state.outcome.is_none() {
        queue.blocking_dispatch(&mut state)?;
    }
    request.destroy();
    activator.destroy();
    let _ = conn.flush();
    match state.outcome {
        Some(WEnum::Value(outcome)) => Ok(outcome),
        Some(WEnum::Unknown(n)) => bail!("the compositor answered with an unknown outcome {n}"),
        None => unreachable!(),
    }
}

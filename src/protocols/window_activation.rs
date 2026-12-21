//! Server side of the `ironland-window-activation-v1` protocol (see
//! `crate::ironland_protocols::window_activation` for the generated bindings
//! and `protocols/ironland-window-activation-v1.xml` for the wire format).
//!
//! A client names a process; the compositor focuses the window of that
//! process or of its closest ancestor that has one (switching to its
//! workspace, like `wlr-foreign-toplevel`'s `activate`). That is how an
//! agent dashboard gets from "agent with pid 1234" to the terminal the agent
//! runs in. Finding the window is [`WindowActivationHandler::activate_process`]
//! (`AnvilState`'s impl in `crate::state`); this module only does the
//! permission and the wire.
//!
//! ## Permission
//!
//! Focusing another program's window is a privilege, so every request is
//! checked against `[window_activation]` in the config
//! ([`ironland_config::WindowActivationSettings::decide`]), keyed by the
//! requesting client's kernel-resolved executable (`ClientState::
//! capture_identity`, the same identity `crate::screencopy` and
//! `crate::clipboard` gate on):
//!
//! - **allow**: carried out.
//! - **deny**: answered `denied`.
//! - **prompt**: the user is asked once per executable through
//!   `crate::permission_prompt` ([`PromptKind::WindowActivation`]). The
//!   request waits for the answer (it is carried out right after "Allow",
//!   instead of failing and expecting a retry the way a capture does), and
//!   the answer is remembered in memory for this compositor process's
//!   lifetime, like the other grant tables. The policy is read anew for
//!   every request, so a config change applies at once; a remembered "Deny"
//!   no longer matters once the program is put into `allowed`.
//!
//! The global is hidden from clients in a VM (`ClientState::vm`) and from
//! sandboxed (security-context) clients, whatever the config says.

use std::collections::HashMap;

use ironland_config::{ActivationDecision, WindowActivationSettings};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
    backend::{ClientId, GlobalId},
};
use smithay::wayland::{Dispatch2, GlobalDispatch2};
use tracing::debug;

use crate::ironland_protocols::window_activation::{
    ironland_window_activation_v1::{self, IronlandWindowActivationV1, Outcome},
    ironland_window_activator_v1::{self, IronlandWindowActivatorV1},
};
use crate::permission_prompt::{PermissionPromptHandler, PromptKind};
use crate::state::ClientState;

/// What the prompt says the program wants to do ("<program> wants to …").
const PROMPT_REASON: &str = "focus the windows of other programs";

/// Lets this module reach the compositor without depending on `AnvilState`.
pub trait WindowActivationHandler: PermissionPromptHandler {
    fn window_activation_state(&mut self) -> &mut WindowActivationState;
    /// The current `[window_activation]` settings.
    fn window_activation_settings(&self) -> &WindowActivationSettings;
    /// The executable behind `client` (see `ClientState::capture_identity`).
    fn window_activation_identity(&self, client: &Client) -> String;
    /// Focuses the window of `pid` or of its closest ancestor with one;
    /// false if there is none.
    fn activate_process(&mut self, pid: u32) -> bool;
}

/// The global, the per-executable answers of the user, and the requests
/// waiting for one.
#[derive(Debug)]
pub struct WindowActivationState {
    global: GlobalId,
    grants: HashMap<String, bool>,
    /// Requests from executables whose prompt is still open: (executable,
    /// pid, the object to answer on).
    waiting: Vec<(String, i32, IronlandWindowActivationV1)>,
}

impl WindowActivationState {
    pub fn new<D>(dh: &DisplayHandle) -> Self
    where
        D: GlobalDispatch<IronlandWindowActivatorV1, GlobalData> + 'static,
    {
        let global = dh.create_global::<D, IronlandWindowActivatorV1, _>(1, GlobalData);
        WindowActivationState {
            global,
            grants: HashMap::new(),
            waiting: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn global(&self) -> GlobalId {
        self.global.clone()
    }
}

/// What a request from `subject` comes to: the config's word, with the
/// user's remembered answer standing in for "prompt".
fn decide(
    settings: &WindowActivationSettings,
    grants: &HashMap<String, bool>,
    subject: &str,
) -> ActivationDecision {
    match settings.decide(subject) {
        ActivationDecision::Prompt => match grants.get(subject) {
            Some(true) => ActivationDecision::Allow,
            Some(false) => ActivationDecision::Deny,
            None => ActivationDecision::Prompt,
        },
        decision => decision,
    }
}

fn carry_out<D: WindowActivationHandler>(
    state: &mut D,
    pid: i32,
    activation: &IronlandWindowActivationV1,
) {
    let found = u32::try_from(pid).is_ok_and(|pid| pid > 0 && state.activate_process(pid));
    debug!(pid, found, "window activation: carried out");
    activation.done(if found {
        Outcome::Activated
    } else {
        Outcome::NotFound
    });
}

/// The user answered the prompt for `subject`: remember it and answer every
/// request that waited for it. Called from
/// `PermissionPromptHandler::internal_prompt_resolved`.
pub fn resolve_grant<D: WindowActivationHandler>(state: &mut D, subject: String, allowed: bool) {
    debug!(%subject, allowed, "window activation: grant decision recorded");
    let activation = state.window_activation_state();
    activation.grants.insert(subject.clone(), allowed);
    let (answered, still_waiting) = std::mem::take(&mut activation.waiting)
        .into_iter()
        .partition(|(s, _, _)| *s == subject);
    activation.waiting = still_waiting;
    for (_, pid, resource) in answered {
        if !resource.is_alive() {
            continue;
        }
        if allowed {
            carry_out(state, pid, &resource);
        } else {
            resource.done(Outcome::Denied);
        }
    }
}

/// Global data of `ironland_window_activator_v1`.
#[derive(Debug)]
pub struct GlobalData;

/// User data of an `ironland_window_activation_v1` object.
#[derive(Debug)]
pub struct ActivationData;

fn may_bind(client: &Client) -> bool {
    client
        .get_data::<ClientState>()
        .is_none_or(|data| data.vm.is_none() && data.security_context.is_none())
}

impl<D> GlobalDispatch2<IronlandWindowActivatorV1, D> for GlobalData
where
    D: WindowActivationHandler + Dispatch<IronlandWindowActivatorV1, GlobalData>,
{
    fn bind(
        &self,
        _state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<IronlandWindowActivatorV1>,
        data_init: &mut DataInit<'_, D>,
    ) {
        data_init.init(resource, GlobalData);
    }

    fn can_view(&self, client: &Client) -> bool {
        may_bind(client)
    }
}

impl<D> Dispatch2<IronlandWindowActivatorV1, D> for GlobalData
where
    D: WindowActivationHandler + Dispatch<IronlandWindowActivationV1, ActivationData>,
{
    fn request(
        &self,
        state: &mut D,
        client: &Client,
        _resource: &IronlandWindowActivatorV1,
        request: ironland_window_activator_v1::Request,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            ironland_window_activator_v1::Request::Destroy => {}
            ironland_window_activator_v1::Request::ActivateProcess { id, pid } => {
                let activation = data_init.init(id, ActivationData);
                let subject = state.window_activation_identity(client);
                let settings = state.window_activation_settings().clone();
                let decision = decide(&settings, &state.window_activation_state().grants, &subject);
                debug!(%subject, pid, ?decision, "window activation requested");
                match decision {
                    ActivationDecision::Allow => carry_out(state, pid, &activation),
                    ActivationDecision::Deny => activation.done(Outcome::Denied),
                    ActivationDecision::Prompt => {
                        state.window_activation_state().waiting.push((
                            subject.clone(),
                            pid,
                            activation,
                        ));
                        state.permission_prompt_state().queue_internal(
                            PromptKind::WindowActivation,
                            subject,
                            PROMPT_REASON.to_string(),
                        );
                    }
                }
            }
        }
    }
}

impl<D: WindowActivationHandler> Dispatch2<IronlandWindowActivationV1, D> for ActivationData {
    fn request(
        &self,
        _state: &mut D,
        _client: &Client,
        _resource: &IronlandWindowActivationV1,
        request: ironland_window_activation_v1::Request,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            ironland_window_activation_v1::Request::Destroy => {}
        }
    }

    fn destroyed(&self, state: &mut D, _client: ClientId, resource: &IronlandWindowActivationV1) {
        state
            .window_activation_state()
            .waiting
            .retain(|(_, _, waiting)| waiting != resource);
    }
}

/// The chain of `pid` and its ancestors, nearest first, as far as `/proc`
/// goes (at most 64 steps, never pid 0 or 1).
pub fn ancestry(pid: u32) -> Vec<u32> {
    ancestry_with(pid, crate::shell::session_restore::parent_pid)
}

fn ancestry_with(pid: u32, parent: impl Fn(u32) -> Option<u32>) -> Vec<u32> {
    let mut chain = Vec::new();
    let mut current = pid;
    while current > 1 && chain.len() < 64 && !chain.contains(&current) {
        chain.push(current);
        match parent(current) {
            Some(next) => current = next,
            None => break,
        }
    }
    chain
}

/// Of `candidates` (each a window and the pid of its process), the window
/// to focus for the process chain `chain` (nearest first): windows of the
/// nearest process win; among one process's windows, `preferred` (e.g. the
/// focused window, then visible ones) ranks lower = better.
pub fn pick<W: Clone>(
    chain: &[u32],
    candidates: &[(W, u32)],
    preferred: impl Fn(&W) -> u8,
) -> Option<W> {
    chain.iter().find_map(|pid| {
        candidates
            .iter()
            .filter(|(_, owner)| owner == pid)
            .min_by_key(|(window, _)| preferred(window))
            .map(|(window, _)| window.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironland_config::WindowActivationPolicy;

    #[test]
    fn ancestry_walks_up_and_stops_at_init_and_loops() {
        let parents: HashMap<u32, u32> = [(500, 400), (400, 300), (300, 1)].into();
        assert_eq!(
            ancestry_with(500, |p| parents.get(&p).copied()),
            vec![500, 400, 300]
        );
        // A process that is gone ends the chain where it is.
        assert_eq!(ancestry_with(77, |_| None), vec![77]);
        // A loop (impossible in /proc, but cheap to guard) doesn't hang.
        let looped: HashMap<u32, u32> = [(10, 11), (11, 10)].into();
        assert_eq!(ancestry_with(10, |p| looped.get(&p).copied()), vec![10, 11]);
        assert!(ancestry_with(1, |_| Some(0)).is_empty());
    }

    #[test]
    fn pick_prefers_the_nearest_process_then_the_preferred_window() {
        let chain = [900, 800, 700];
        // "a" and "b" belong to the terminal (800), "c" to its parent (700).
        let windows = [("c", 700), ("a", 800), ("b", 800), ("x", 123)];
        assert_eq!(pick(&chain, &windows, |_| 0), Some("a"));
        assert_eq!(
            pick(&chain, &windows, |w| if *w == "b" { 0 } else { 1 }),
            Some("b")
        );
        assert_eq!(pick(&[700], &windows, |_| 0), Some("c"));
        assert_eq!(pick(&[5], &windows, |_| 0), None);
    }

    #[test]
    fn remembered_answers_only_stand_in_for_prompt() {
        let mut settings = WindowActivationSettings::default();
        let mut grants = HashMap::new();
        assert_eq!(
            decide(&settings, &grants, "/bin/a"),
            ActivationDecision::Prompt
        );
        grants.insert("/bin/a".to_string(), false);
        assert_eq!(
            decide(&settings, &grants, "/bin/a"),
            ActivationDecision::Deny
        );
        // Put on the allow list later, a remembered "deny" doesn't matter.
        settings.allowed = vec!["/bin/a".into()];
        assert_eq!(
            decide(&settings, &grants, "/bin/a"),
            ActivationDecision::Allow
        );
        grants.insert("/bin/b".to_string(), true);
        assert_eq!(
            decide(&settings, &grants, "/bin/b"),
            ActivationDecision::Allow
        );
        settings.policy = WindowActivationPolicy::Deny;
        assert_eq!(
            decide(&settings, &grants, "/bin/b"),
            ActivationDecision::Deny
        );
        settings.policy = WindowActivationPolicy::Allowlist;
        assert_eq!(
            decide(&settings, &grants, "/bin/b"),
            ActivationDecision::Deny
        );
    }
}

/// The protocol on the wire: a real `wayland-client` against the server
/// over a socketpair, with a fake window lookup.
#[cfg(test)]
mod wire_tests {
    use std::{
        os::unix::net::UnixStream,
        sync::{Arc, Mutex, mpsc},
        thread::JoinHandle,
        time::Duration,
    };

    use ironland_config::WindowActivationPolicy;
    use smithay::{delegate_dispatch2, reexports::wayland_server::Display};
    use wayland_client::{
        Connection, Dispatch as ClientDispatch, QueueHandle, WEnum,
        globals::{GlobalListContents, registry_queue_init},
        protocol::wl_registry,
    };

    use super::*;
    use crate::permission_prompt::PermissionPromptManagerState;

    mod client {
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
            wayland_scanner::generate_interfaces!("./protocols/ironland-window-activation-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("./protocols/ironland-window-activation-v1.xml");
    }
    use client::{
        ironland_window_activation_v1 as c_activation, ironland_window_activator_v1 as c_activator,
    };

    /// The pid the fake lookup has a window for.
    const WINDOW_PID: i32 = 4242;

    enum Command {
        Answer(bool),
        Stop,
    }

    struct TestState {
        activation: WindowActivationState,
        prompt: PermissionPromptManagerState,
        settings: WindowActivationSettings,
        /// Every pid the lookup was asked for.
        looked_up: Arc<Mutex<Vec<u32>>>,
        /// How many prompts are queued, after every dispatch.
        prompts: Arc<Mutex<usize>>,
    }

    impl PermissionPromptHandler for TestState {
        fn permission_prompt_state(&mut self) -> &mut PermissionPromptManagerState {
            &mut self.prompt
        }
        fn internal_prompt_resolved(&mut self, kind: PromptKind, subject: String, allowed: bool) {
            assert_eq!(kind, PromptKind::WindowActivation);
            resolve_grant(self, subject, allowed);
        }
    }

    impl WindowActivationHandler for TestState {
        fn window_activation_state(&mut self) -> &mut WindowActivationState {
            &mut self.activation
        }
        fn window_activation_settings(&self) -> &WindowActivationSettings {
            &self.settings
        }
        fn window_activation_identity(&self, _client: &Client) -> String {
            "/usr/bin/agent-beacon".to_string()
        }
        fn activate_process(&mut self, pid: u32) -> bool {
            self.looked_up.lock().unwrap().push(pid);
            pid == WINDOW_PID as u32
        }
    }

    delegate_dispatch2!(TestState);

    struct Server {
        commands: mpsc::Sender<Command>,
        looked_up: Arc<Mutex<Vec<u32>>>,
        prompts: Arc<Mutex<usize>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Server {
        fn start(
            policy: WindowActivationPolicy,
            stream: UnixStream,
            client_state: ClientState,
        ) -> Server {
            let (commands, rx) = mpsc::channel::<Command>();
            let looked_up = Arc::new(Mutex::new(Vec::new()));
            let prompts = Arc::new(Mutex::new(0));
            let (looked_up_in, prompts_in) = (looked_up.clone(), prompts.clone());
            let thread = std::thread::spawn(move || {
                let mut display = Display::<TestState>::new().unwrap();
                let dh = display.handle();
                let mut state = TestState {
                    activation: WindowActivationState::new::<TestState>(&dh),
                    prompt: PermissionPromptManagerState::new::<TestState, _>(&dh, |_| false),
                    settings: WindowActivationSettings {
                        policy,
                        allowed: Vec::new(),
                    },
                    looked_up: looked_up_in,
                    prompts: prompts_in,
                };
                display
                    .handle()
                    .insert_client(stream, Arc::new(client_state))
                    .unwrap();
                loop {
                    display.dispatch_clients(&mut state).unwrap();
                    while let Ok(command) = rx.try_recv() {
                        match command {
                            Command::Answer(allow) => {
                                crate::permission_prompt::answer(&mut state, allow);
                            }
                            Command::Stop => return,
                        }
                    }
                    *state.prompts.lock().unwrap() = usize::from(state.prompt.is_visible());
                    display.flush_clients().unwrap();
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            Server {
                commands,
                looked_up,
                prompts,
                thread: Some(thread),
            }
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.commands.send(Command::Stop);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    #[derive(Default)]
    struct App {
        log: Vec<String>,
    }

    impl ClientDispatch<wl_registry::WlRegistry, GlobalListContents> for App {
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

    impl ClientDispatch<c_activator::IronlandWindowActivatorV1, ()> for App {
        fn event(
            _: &mut Self,
            _: &c_activator::IronlandWindowActivatorV1,
            _: c_activator::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl ClientDispatch<c_activation::IronlandWindowActivationV1, i32> for App {
        fn event(
            app: &mut Self,
            _: &c_activation::IronlandWindowActivationV1,
            event: c_activation::Event,
            pid: &i32,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let c_activation::Event::Done { outcome } = event;
            let outcome = match outcome {
                WEnum::Value(v) => format!("{v:?}"),
                WEnum::Unknown(n) => format!("?{n}"),
            };
            app.log.push(format!("{pid} {outcome}"));
        }
    }

    struct TestClient {
        queue: wayland_client::EventQueue<App>,
        app: App,
        activator: c_activator::IronlandWindowActivatorV1,
        _conn: Connection,
    }

    impl TestClient {
        fn bind(stream: UnixStream) -> Option<TestClient> {
            let conn = Connection::from_socket(stream).unwrap();
            let (globals, mut queue) = registry_queue_init::<App>(&conn).unwrap();
            let mut app = App::default();
            queue.roundtrip(&mut app).unwrap();
            let activator = globals
                .bind::<c_activator::IronlandWindowActivatorV1, _, _>(&queue.handle(), 1..=1, ())
                .ok()?;
            Some(TestClient {
                queue,
                app,
                activator,
                _conn: conn,
            })
        }

        fn activate(&self, pid: i32) -> c_activation::IronlandWindowActivationV1 {
            self.activator
                .activate_process(pid, &self.queue.handle(), pid)
        }

        /// Round-trips until the log has `n` entries (or a while has passed).
        fn wait_for_log(&mut self, n: usize) -> Vec<String> {
            for _ in 0..100 {
                self.queue.roundtrip(&mut self.app).unwrap();
                if self.app.log.len() >= n {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.app.log.clone()
        }
    }

    fn start(policy: WindowActivationPolicy) -> (Server, TestClient) {
        let (client_end, server_end) = UnixStream::pair().unwrap();
        let server = Server::start(policy, server_end, ClientState::default());
        let client = TestClient::bind(client_end).expect("the global should be advertised");
        (server, client)
    }

    #[test]
    fn allow_carries_requests_out_at_once() {
        let (server, mut client) = start(WindowActivationPolicy::Allow);
        client.activate(WINDOW_PID);
        client.activate(17);
        client.activate(-3);
        assert_eq!(
            client.wait_for_log(3),
            ["4242 Activated", "17 NotFound", "-3 NotFound"]
        );
        // A negative pid never reaches the lookup.
        assert_eq!(*server.looked_up.lock().unwrap(), [4242, 17]);
    }

    #[test]
    fn deny_refuses_without_looking() {
        let (server, mut client) = start(WindowActivationPolicy::Deny);
        client.activate(WINDOW_PID);
        assert_eq!(client.wait_for_log(1), ["4242 Denied"]);
        assert!(server.looked_up.lock().unwrap().is_empty());
        assert_eq!(*server.prompts.lock().unwrap(), 0);
    }

    #[test]
    fn prompt_waits_for_the_answer_and_remembers_it() {
        let (server, mut client) = start(WindowActivationPolicy::Prompt);
        client.activate(WINDOW_PID);
        let withdrawn = client.activate(1111);
        client.activate(WINDOW_PID);
        assert!(
            client.wait_for_log(1).is_empty(),
            "nothing before the user answers"
        );
        withdrawn.destroy();
        client.wait_for_log(0);
        assert_eq!(
            *server.prompts.lock().unwrap(),
            1,
            "one prompt for both requests"
        );

        server.commands.send(Command::Answer(true)).unwrap();
        assert_eq!(client.wait_for_log(2), ["4242 Activated", "4242 Activated"]);
        client.activate(WINDOW_PID);
        assert_eq!(client.wait_for_log(3)[2], "4242 Activated");
        assert_eq!(*server.prompts.lock().unwrap(), 0, "no second prompt");
        // The withdrawn request was never carried out.
        assert_eq!(*server.looked_up.lock().unwrap(), [4242, 4242, 4242]);
    }

    #[test]
    fn a_denied_prompt_refuses_now_and_later() {
        let (server, mut client) = start(WindowActivationPolicy::Prompt);
        client.activate(WINDOW_PID);
        client.wait_for_log(0);
        server.commands.send(Command::Answer(false)).unwrap();
        assert_eq!(client.wait_for_log(1), ["4242 Denied"]);
        client.activate(WINDOW_PID);
        assert_eq!(client.wait_for_log(2), ["4242 Denied", "4242 Denied"]);
        assert!(server.looked_up.lock().unwrap().is_empty());
    }

    #[test]
    fn hidden_from_vm_and_sandboxed_clients() {
        let (client_end, server_end) = UnixStream::pair().unwrap();
        let vm_client = ClientState {
            vm: Some(3),
            ..ClientState::default()
        };
        let _server = Server::start(WindowActivationPolicy::Allow, server_end, vm_client);
        assert!(TestClient::bind(client_end).is_none());
    }
}

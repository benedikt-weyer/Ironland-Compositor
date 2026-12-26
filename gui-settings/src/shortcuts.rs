//! The Shortcuts page: one row per compositor action, and the "shell
//! events" (`shortcut:<name>` bindings to a name a client registers over
//! `ironland-shortcuts-v1`), which can be added and removed freely.

use std::collections::{BTreeSet, HashMap};

use iced::{
    Element, Length,
    widget::{button, column, pick_list, row, text, text_input},
};
use ironland_config::{Config, known_actions};

use crate::{fields::split_list, ui};

const EVENT_PREFIX: &str = "shortcut:";

/// Named shortcuts caelestia-shell registers (see its
/// `modules/Shortcuts.qml`), offered as suggestions. Any other name can
/// still be typed in.
const ADVERTISED_EVENTS: &[(&str, &str)] = &[
    ("launcher", "Shell: toggle launcher"),
    ("showall", "Shell: toggle launcher/dashboard/OSD"),
    ("dashboard", "Shell: toggle dashboard"),
    ("session", "Shell: toggle session menu"),
    ("sidebar", "Shell: toggle sidebar"),
    ("utilities", "Shell: toggle utilities"),
    ("nexus", "Shell: open nexus"),
    ("launcherInterrupt", "Shell: interrupt launcher keybind"),
    ("screenshot", "Shell: take a screenshot"),
    ("mediaToggle", "Shell: play/pause media"),
    ("mediaPrev", "Shell: previous track"),
    ("mediaNext", "Shell: next track"),
    ("volumeMute", "Shell: mute volume"),
];

fn event_label(name: &str) -> String {
    ADVERTISED_EVENTS
        .iter()
        .find(|(event, _)| *event == name)
        .map_or_else(|| format!("Shell: {name}"), |(_, label)| label.to_string())
}

fn action_label(action: &str) -> &str {
    match action {
        "quit" => "Quit compositor",
        "run_terminal" => "Open terminal",
        "toggle_launcher" => "Toggle app launcher",
        "open_browser" => "Open browser",
        "open_file_manager" => "Open file manager",
        "toggle_floating" => "Toggle floating/tiled",
        "kill_window" => "Kill active window",
        "focus_left" => "Focus window: left",
        "focus_right" => "Focus window: right",
        "focus_up" => "Focus window: up",
        "focus_down" => "Focus window: down",
        "swap_left" => "Swap window: left",
        "swap_right" => "Swap window: right",
        "swap_up" => "Swap window: up",
        "swap_down" => "Swap window: down",
        "resize_left" => "Resize tiled window: left",
        "resize_right" => "Resize tiled window: right",
        "resize_up" => "Resize tiled window: up",
        "resize_down" => "Resize tiled window: down",
        "workspace_left" => "Switch workspace: previous",
        "workspace_right" => "Switch workspace: next",
        "move_workspace_left" => "Move window to workspace: previous",
        "move_workspace_right" => "Move window to workspace: next",
        "move_workspace_left_follow" => "Move window to workspace and follow: previous",
        "move_workspace_right_follow" => "Move window to workspace and follow: next",
        "move_monitor_left" => "Move window to monitor: left",
        "move_monitor_right" => "Move window to monitor: right",
        "move_monitor_up" => "Move window to monitor: up",
        "move_monitor_down" => "Move window to monitor: down",
        "scale_up" => "Increase output scale",
        "scale_down" => "Decrease output scale",
        "toggle_preview" => "Toggle window preview",
        "rotate_output" => "Rotate output",
        "reset_outputs" => "Reset all monitors to automatic",
        "toggle_tint" => "Toggle debug tint",
        "toggle_decorations" => "Toggle window decorations",
        "lock_screen" => "Lock screen",
        "toggle_overview" => "Toggle workspace overview",
        "toggle_vm_overview" => "Toggle VM overview",
        other => other,
    }
}

/// The combos bound to `action`; a missing entry is the same as none.
fn bound<'a>(cfg: &'a Config, action: &str) -> &'a [String] {
    cfg.shortcuts.get(action).map_or(&[], Vec::as_slice)
}

fn differs(cfg: &Config, defaults: &Config, action: &str) -> bool {
    bound(cfg, action) != bound(defaults, action)
}

/// Event names that have a binding, sorted.
fn bound_events(cfg: &Config) -> BTreeSet<String> {
    cfg.shortcuts
        .iter()
        .filter(|(_, combos)| !combos.is_empty())
        .filter_map(|(action, _)| action.strip_prefix(EVENT_PREFIX))
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone)]
pub enum Message {
    Edit(String, String),
    Reset(String),
    PickSuggestion(String),
    AddSuggestion,
    CustomName(String),
    AddCustom,
    RemoveEvent(String),
}

#[derive(Debug, Default)]
pub struct State {
    /// The text of each edited row, so a half-typed list ("super+a, ")
    /// isn't normalized away under the cursor.
    drafts: HashMap<String, String>,
    events: BTreeSet<String>,
    suggestion: Option<String>,
    custom: String,
}

impl State {
    pub fn new(cfg: &Config) -> State {
        State {
            events: bound_events(cfg),
            ..State::default()
        }
    }

    /// Whether anything on the page differs from the defaults.
    pub fn page_differs(cfg: &Config, defaults: &Config) -> bool {
        cfg.shortcuts
            .keys()
            .chain(defaults.shortcuts.keys())
            .any(|action| differs(cfg, defaults, action))
    }

    pub fn reset_page(&mut self, cfg: &mut Config, defaults: &Config) {
        cfg.shortcuts = defaults.shortcuts.clone();
        *self = State::new(cfg);
    }

    pub fn update(&mut self, cfg: &mut Config, defaults: &Config, message: Message) {
        match message {
            Message::Edit(action, input) => {
                cfg.shortcuts.insert(action.clone(), split_list(&input));
                self.drafts.insert(action, input);
            }
            Message::Reset(action) => {
                self.drafts.remove(&action);
                match defaults.shortcuts.get(&action) {
                    Some(combos) => cfg.shortcuts.insert(action, combos.clone()),
                    None => cfg.shortcuts.remove(&action),
                };
            }
            Message::PickSuggestion(name) => self.suggestion = Some(name),
            Message::AddSuggestion => {
                if let Some(name) = self.suggestion.take() {
                    self.events.insert(name);
                }
            }
            Message::CustomName(name) => self.custom = name,
            Message::AddCustom => {
                let name = self.custom.trim();
                let name = name.strip_prefix(EVENT_PREFIX).unwrap_or(name);
                if !name.is_empty() {
                    self.events.insert(name.to_string());
                    self.custom.clear();
                }
            }
            Message::RemoveEvent(name) => {
                let action = format!("{EVENT_PREFIX}{name}");
                // An explicit empty list rather than no entry: without one,
                // an event with a built-in binding (the launcher) would get
                // it back on the next load.
                cfg.shortcuts.insert(action.clone(), Vec::new());
                self.drafts.remove(&action);
                self.events.remove(&name);
            }
        }
    }

    fn input_row<'a>(
        &'a self,
        cfg: &'a Config,
        defaults: &'a Config,
        action: String,
        label: String,
        placeholder: &'a str,
        remove: Option<Message>,
    ) -> Element<'a, Message> {
        let value = self
            .drafts
            .get(&action)
            .cloned()
            .unwrap_or_else(|| bound(cfg, &action).join(", "));
        let reset = differs(cfg, defaults, &action).then(|| Message::Reset(action.clone()));
        let input = text_input(placeholder, &value).on_input({
            let action = action.clone();
            move |input| Message::Edit(action.clone(), input)
        });
        let control: Element<'a, Message> = match remove {
            Some(remove) => row![
                input,
                ui::icon_button("trash-2", "Remove this event", Some(remove))
            ]
            .spacing(6)
            .align_y(iced::Center)
            .into(),
            None => input.into(),
        };
        row![
            text(label).width(ui::LABEL_WIDTH),
            iced::widget::container(control).width(Length::Fill),
            ui::reset_slot(reset),
        ]
        .spacing(12)
        .align_y(iced::Center)
        .into()
    }

    pub fn view<'a>(&'a self, cfg: &'a Config, defaults: &'a Config) -> Element<'a, Message> {
        let actions = known_actions()
            .into_iter()
            .map(|action| {
                self.input_row(
                    cfg,
                    defaults,
                    action.to_string(),
                    action_label(action).to_string(),
                    "e.g. super+shift+q",
                    None,
                )
            })
            .collect();

        let mut events: Vec<Element<'a, Message>> = self
            .events
            .iter()
            .map(|name| {
                self.input_row(
                    cfg,
                    defaults,
                    format!("{EVENT_PREFIX}{name}"),
                    event_label(name),
                    "e.g. super+g",
                    Some(Message::RemoveEvent(name.clone())),
                )
            })
            .collect();

        let suggestions: Vec<String> = ADVERTISED_EVENTS
            .iter()
            .map(|(name, _)| name.to_string())
            .filter(|name| !self.events.contains(name))
            .collect();
        events.push(
            row![
                pick_list(
                    suggestions,
                    self.suggestion.clone(),
                    Message::PickSuggestion
                )
                .placeholder("Pick an advertised event…")
                .width(Length::Fill),
                button(text("Add"))
                    .on_press_maybe(self.suggestion.is_some().then_some(Message::AddSuggestion))
                    .style(button::secondary),
            ]
            .spacing(12)
            .into(),
        );
        events.push(
            row![
                text_input(
                    "Custom event name (e.g. one a third-party client advertises)",
                    &self.custom,
                )
                .on_input(Message::CustomName)
                .on_submit(Message::AddCustom),
                button(text("Add"))
                    .on_press_maybe((!self.custom.trim().is_empty()).then_some(Message::AddCustom))
                    .style(button::secondary),
            ]
            .spacing(12)
            .into(),
        );

        column![
            ui::section(
                "Compositor actions",
                actions,
                "Separate several key combos for the same action with commas. A combo is modifiers and a key joined with '+', e.g. \"super+alt+left\".",
            ),
            ui::section(
                "Shell events",
                events,
                "Binds a key to a named shortcut a client requests over ironland-shortcuts-v1 (get_shortcut) instead of one of the compositor's own actions above; caelestia-shell registers the ones suggested here. A name no client is listening for simply never fires.",
            ),
        ]
        .spacing(20)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_an_event_with_a_default_keeps_it_unbound() {
        let defaults = Config::default();
        let mut cfg = Config::default();
        let mut state = State::new(&cfg);
        assert!(state.events.contains("launcher"));
        state.update(&mut cfg, &defaults, Message::RemoveEvent("launcher".into()));
        assert_eq!(cfg.shortcuts["shortcut:launcher"], Vec::<String>::new());
        assert!(!state.events.contains("launcher"));
        assert!(State::page_differs(&cfg, &defaults));
        state.reset_page(&mut cfg, &defaults);
        assert!(state.events.contains("launcher"));
        assert!(!State::page_differs(&cfg, &defaults));
    }

    #[test]
    fn an_added_event_without_combos_is_no_change() {
        let defaults = Config::default();
        let mut cfg = Config::default();
        let mut state = State::new(&cfg);
        state.update(
            &mut cfg,
            &defaults,
            Message::CustomName(" shortcut:foo ".into()),
        );
        state.update(&mut cfg, &defaults, Message::AddCustom);
        assert!(state.events.contains("foo"));
        assert!(!State::page_differs(&cfg, &defaults));
        state.update(
            &mut cfg,
            &defaults,
            Message::Edit("shortcut:foo".into(), "super+g, ".into()),
        );
        assert_eq!(cfg.shortcuts["shortcut:foo"], ["super+g"]);
        assert_eq!(state.drafts["shortcut:foo"], "super+g, ");
    }

    #[test]
    fn every_action_has_a_label() {
        for action in known_actions() {
            assert_ne!(action_label(action), action, "{action} has no label");
        }
    }
}

//! The Monitors page: one card per configured or connected monitor (by
//! connector name, e.g. "eDP-1"), plus a diagram of the connected ones that
//! can be dragged into place.

use std::collections::{BTreeSet, HashMap};

use iced::{
    Element, Length, Task,
    widget::{button, column, container, pick_list, row, text, text_input},
};
use ironland_config::{
    Config, InputDeviceSettings, OutputPosition, OutputSettings, Rotation, WorkspaceMode,
    detect::{DetectedOutput, format_refresh},
    tablets::Tablet,
};

use crate::{diagram::Diagram, ui};

/// How a monitor is placed, as one choice: the shapes of
/// [`OutputPosition`], plus "not set" and mirroring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionMode {
    Auto,
    RightOf,
    LeftOf,
    Above,
    Below,
    Absolute,
    Mirror,
}

const POSITION_MODES: &[PositionMode] = &[
    PositionMode::Auto,
    PositionMode::RightOf,
    PositionMode::LeftOf,
    PositionMode::Above,
    PositionMode::Below,
    PositionMode::Absolute,
    PositionMode::Mirror,
];

impl std::fmt::Display for PositionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PositionMode::Auto => "Extend (auto-placed)",
            PositionMode::RightOf => "Extend: right of…",
            PositionMode::LeftOf => "Extend: left of…",
            PositionMode::Above => "Extend: above…",
            PositionMode::Below => "Extend: below…",
            PositionMode::Absolute => "Extend: at position…",
            PositionMode::Mirror => "Duplicate (mirror)…",
        })
    }
}

impl PositionMode {
    pub fn of(settings: &OutputSettings) -> PositionMode {
        if settings.mirror_of.is_some() {
            return PositionMode::Mirror;
        }
        match &settings.position {
            None => PositionMode::Auto,
            Some(OutputPosition::RightOf { .. }) => PositionMode::RightOf,
            Some(OutputPosition::LeftOf { .. }) => PositionMode::LeftOf,
            Some(OutputPosition::Above { .. }) => PositionMode::Above,
            Some(OutputPosition::Below { .. }) => PositionMode::Below,
            Some(OutputPosition::Absolute { .. }) => PositionMode::Absolute,
        }
    }
}

/// What the position controls of one card show. The config only ever holds
/// a complete placement, so while one is being typed (a mode picked but its
/// target or coordinates not filled in yet) the card keeps it here; the
/// monitor stays auto-placed in the config until it is complete.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionDraft {
    pub mode: PositionMode,
    pub target: String,
    pub x: String,
    pub y: String,
}

impl PositionDraft {
    pub fn of(settings: &OutputSettings) -> PositionDraft {
        let mut draft = PositionDraft {
            mode: PositionMode::of(settings),
            target: String::new(),
            x: String::new(),
            y: String::new(),
        };
        if let Some(target) = &settings.mirror_of {
            draft.target = target.clone();
        } else {
            match &settings.position {
                None => {}
                Some(OutputPosition::RightOf { right_of: t })
                | Some(OutputPosition::LeftOf { left_of: t })
                | Some(OutputPosition::Above { above: t })
                | Some(OutputPosition::Below { below: t }) => draft.target = t.clone(),
                Some(OutputPosition::Absolute { x, y }) => {
                    draft.x = x.to_string();
                    draft.y = y.to_string();
                }
            }
        }
        draft
    }

    /// `settings` with its placement replaced by this draft's, as far as
    /// the draft is complete (otherwise auto-placed).
    pub fn apply(&self, mut settings: OutputSettings) -> OutputSettings {
        settings.mirror_of = None;
        settings.position = None;
        let target = self.target.trim().to_string();
        let has_target = !target.is_empty();
        match self.mode {
            PositionMode::Auto => {}
            PositionMode::Mirror if has_target => settings.mirror_of = Some(target),
            PositionMode::RightOf if has_target => {
                settings.position = Some(OutputPosition::RightOf { right_of: target })
            }
            PositionMode::LeftOf if has_target => {
                settings.position = Some(OutputPosition::LeftOf { left_of: target })
            }
            PositionMode::Above if has_target => {
                settings.position = Some(OutputPosition::Above { above: target })
            }
            PositionMode::Below if has_target => {
                settings.position = Some(OutputPosition::Below { below: target })
            }
            PositionMode::Absolute => {
                if let (Ok(x), Ok(y)) = (self.x.trim().parse(), self.y.trim().parse()) {
                    settings.position = Some(OutputPosition::Absolute { x, y });
                }
            }
            _ => {}
        }
        settings
    }

    /// What's missing before this draft is a placement, if anything.
    fn problem(&self) -> Option<&'static str> {
        match self.mode {
            PositionMode::Auto => None,
            PositionMode::Absolute => {
                let valid = |s: &str| s.trim().parse::<i32>().is_ok();
                (!valid(&self.x) || !valid(&self.y))
                    .then_some("Enter whole-number X and Y; until then the monitor is auto-placed.")
            }
            _ => self.target.trim().is_empty().then_some(
                "Enter the other monitor's connector name; until then the monitor is auto-placed.",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshChoice(pub Option<i32>);

impl std::fmt::Display for RefreshChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => f.write_str("Automatic"),
            Some(rate) => f.write_str(&format_refresh(rate)),
        }
    }
}

/// The monitor a tablet points at: a connector name, or picked by the
/// compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabletTarget {
    pub output: Option<String>,
    label: String,
}

impl std::fmt::Display for TabletTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationChoice(pub Rotation);

const ROTATIONS: [RotationChoice; 4] = [
    RotationChoice(Rotation::None),
    RotationChoice(Rotation::Quarter),
    RotationChoice(Rotation::Half),
    RotationChoice(Rotation::ThreeQuarters),
];

impl std::fmt::Display for RotationChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            Rotation::None => "Not rotated",
            Rotation::Quarter => "90° clockwise",
            Rotation::Half => "180°",
            Rotation::ThreeQuarters => "90° counter-clockwise",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Primary,
    Refresh,
    Rotation,
    Detached,
    Position,
}

#[derive(Debug, Clone)]
pub enum Message {
    Detect,
    Detected(Result<Vec<DetectedOutput>, String>),
    Primary(String, bool),
    Refresh(String, RefreshChoice),
    Rotate(String, Rotation),
    /// Leave the monitor out of the combined workspace switching, or not.
    Detach(String, bool),
    Mode(String, PositionMode),
    Target(String, String),
    X(String, String),
    Y(String, String),
    ResetPart(String, Part),
    ResetMonitor(String),
    /// A monitor was dragged in the diagram to this logical position.
    Dropped {
        name: String,
        x: i32,
        y: i32,
    },
    NewName(String),
    Add,
    /// Point the named tablet at a connector, or back to automatic.
    AssignTablet(String, Option<String>),
    RotateTablet(String, Rotation),
}

#[derive(Debug, Default)]
pub struct State {
    detecting: bool,
    detected: Vec<DetectedOutput>,
    tablets: Vec<Tablet>,
    detection_error: Option<String>,
    drafts: HashMap<String, PositionDraft>,
    new_name: String,
    add_error: Option<String>,
}

/// Stores `settings` for `name`, dropping the entry once it's all defaults
/// (so an untouched monitor doesn't get an empty table in the file).
fn store(cfg: &mut Config, name: &str, settings: OutputSettings) {
    if settings == OutputSettings::default() {
        cfg.outputs.remove(name);
    } else {
        cfg.outputs.insert(name.to_string(), settings);
    }
}

/// Like [`store`], for a tablet.
fn store_tablet(cfg: &mut Config, name: String, settings: InputDeviceSettings) {
    if settings == InputDeviceSettings::default() {
        cfg.input_devices.remove(&name);
    } else {
        cfg.input_devices.insert(name, settings);
    }
}

impl State {
    pub fn new() -> (State, Task<Message>) {
        let mut state = State::default();
        let task = state.detect();
        (state, task)
    }

    fn detect(&mut self) -> Task<Message> {
        self.detecting = true;
        self.tablets = ironland_config::tablets::detect();
        Task::perform(
            crate::blocking(ironland_config::detect::detect),
            Message::Detected,
        )
    }

    fn draft(&self, cfg: &Config, name: &str) -> PositionDraft {
        self.drafts
            .get(name)
            .cloned()
            .unwrap_or_else(|| PositionDraft::of(&cfg.output_settings(name)))
    }

    fn edit_draft(&mut self, cfg: &mut Config, name: &str, edit: impl FnOnce(&mut PositionDraft)) {
        let mut draft = self.draft(cfg, name);
        edit(&mut draft);
        store(cfg, name, draft.apply(cfg.output_settings(name)));
        self.drafts.insert(name.to_string(), draft);
    }

    /// Forgets what the cards are showing, e.g. after the whole page was
    /// reset.
    pub fn clear_drafts(&mut self) {
        self.drafts.clear();
    }

    pub fn update(&mut self, cfg: &mut Config, message: Message) -> Task<Message> {
        match message {
            Message::Detect => return self.detect(),
            Message::Detected(result) => {
                self.detecting = false;
                match result {
                    Ok(outputs) => {
                        self.detected = outputs;
                        self.detection_error = None;
                    }
                    Err(err) => self.detection_error = Some(err),
                }
            }
            Message::Primary(name, primary) => {
                let mut settings = cfg.output_settings(&name);
                settings.primary = primary;
                store(cfg, &name, settings);
            }
            Message::Refresh(name, choice) => {
                let mut settings = cfg.output_settings(&name);
                settings.refresh_rate = choice.0;
                store(cfg, &name, settings);
            }
            Message::Rotate(name, rotation) => {
                let mut settings = cfg.output_settings(&name);
                settings.rotation = rotation;
                store(cfg, &name, settings);
            }
            Message::Detach(name, detached) => {
                let mut settings = cfg.output_settings(&name);
                settings.detached_workspaces = detached;
                store(cfg, &name, settings);
            }
            Message::Mode(name, mode) => self.edit_draft(cfg, &name, |d| d.mode = mode),
            Message::Target(name, target) => self.edit_draft(cfg, &name, |d| d.target = target),
            Message::X(name, x) => self.edit_draft(cfg, &name, |d| d.x = x),
            Message::Y(name, y) => self.edit_draft(cfg, &name, |d| d.y = y),
            Message::ResetPart(name, part) => {
                let mut settings = cfg.output_settings(&name);
                match part {
                    Part::Primary => settings.primary = false,
                    Part::Refresh => settings.refresh_rate = None,
                    Part::Rotation => settings.rotation = Rotation::None,
                    Part::Detached => settings.detached_workspaces = false,
                    Part::Position => {
                        settings.mirror_of = None;
                        settings.position = None;
                        self.drafts.remove(&name);
                    }
                }
                store(cfg, &name, settings);
            }
            Message::ResetMonitor(name) => {
                cfg.outputs.remove(&name);
                self.drafts.remove(&name);
            }
            Message::Dropped { name, x, y } => {
                let mut settings = cfg.output_settings(&name);
                settings.mirror_of = None;
                settings.position = Some(OutputPosition::Absolute { x, y });
                store(cfg, &name, settings);
                self.drafts.remove(&name);
            }
            Message::AssignTablet(name, output) => {
                let settings = cfg.input_device_settings(&name);
                store_tablet(cfg, name, InputDeviceSettings { output, ..settings });
            }
            Message::RotateTablet(name, rotation) => {
                let settings = cfg.input_device_settings(&name);
                store_tablet(
                    cfg,
                    name,
                    InputDeviceSettings {
                        rotation,
                        ..settings
                    },
                );
            }
            Message::NewName(name) => {
                self.new_name = name;
                self.add_error = None;
            }
            Message::Add => {
                let name = self.new_name.trim().to_string();
                if name.is_empty() {
                    return Task::none();
                }
                if cfg.outputs.contains_key(&name) || self.detected.iter().any(|o| o.name == name) {
                    self.add_error = Some(format!("{name} is already listed."));
                    return Task::none();
                }
                // An entry the config file keeps even while it's all
                // defaults would be dropped again by `store`, so the card is
                // kept visible through a draft instead.
                self.drafts
                    .insert(name.clone(), PositionDraft::of(&OutputSettings::default()));
                self.new_name.clear();
            }
        }
        Task::none()
    }

    /// Connector names to show a card for: configured, connected, or added
    /// on this page.
    fn names(&self, cfg: &Config) -> Vec<String> {
        let mut names: BTreeSet<String> = cfg.outputs.keys().cloned().collect();
        names.extend(self.detected.iter().map(|o| o.name.clone()));
        names.extend(self.drafts.keys().cloned());
        names.into_iter().collect()
    }

    pub fn view<'a>(&'a self, cfg: &'a Config) -> Element<'a, Message> {
        let status: Element<'a, Message> = if self.detecting {
            ui::hint("Detecting connected monitors…")
        } else if let Some(err) = &self.detection_error {
            ui::error(format!(
                "Automatic detection unavailable: {err}. You can still add a connector by name."
            ))
        } else {
            ui::hint(format!(
                "{} connected monitor(s) detected.",
                self.detected.len()
            ))
        };
        let header = row![
            container(status).width(Length::Fill),
            button(row![ui::icon("refresh-cw"), text("Detect monitors")].spacing(6))
                .on_press_maybe((!self.detecting).then_some(Message::Detect))
                .style(button::secondary),
        ]
        .spacing(12)
        .align_y(iced::Center);

        let mut content = column![header].spacing(20);

        if !self.detected.is_empty() {
            let diagram = Diagram::new(effective_rects(&self.detected, cfg));
            content = content.push(ui::section(
                "Display arrangement",
                vec![
                    iced::widget::canvas(diagram)
                        .width(Length::Fill)
                        .height(280)
                        .into(),
                ],
                "Drag displays to arrange them. Edges and corners snap together; dropping a display stores its exact logical position.",
            ));
        }

        for name in self.names(cfg) {
            content = content.push(self.card(cfg, name));
        }

        content = content.push(self.tablets_section(cfg));

        let add = row![
            text_input(
                "Connector name, e.g. \"eDP-1\" or \"HDMI-A-1\"",
                &self.new_name
            )
            .on_input(Message::NewName)
            .on_submit(Message::Add),
            button(row![ui::icon("plus"), text("Add monitor")].spacing(6))
                .on_press(Message::Add)
                .style(button::secondary),
        ]
        .spacing(12)
        .align_y(iced::Center);
        let mut add_rows = vec![add.into()];
        if let Some(err) = &self.add_error {
            add_rows.push(ui::error(err.as_str()));
        }
        content = content.push(ui::section(
            "Another monitor",
            add_rows,
            "Connected monitors are detected through the compositor's Wayland output information. A monitor without a saved position is auto-placed to the right of the others.",
        ));

        content.into()
    }

    /// The connected tablets, and the assigned ones that aren't connected.
    fn tablets_section<'a>(&'a self, cfg: &'a Config) -> Element<'a, Message> {
        let mut names: BTreeSet<&str> = cfg.input_devices.keys().map(String::as_str).collect();
        names.extend(self.tablets.iter().map(|t| t.name.as_str()));
        let mut rows: Vec<Element<'a, Message>> = names
            .into_iter()
            .flat_map(|name| {
                let settings = cfg.input_device_settings(name);
                let targets = self.tablet_targets(&settings);
                let selected = targets
                    .iter()
                    .find(|t| t.output == settings.output)
                    .cloned();
                let monitor = ui::setting_row(
                    name,
                    pick_list(targets, selected, move |target: TabletTarget| {
                        Message::AssignTablet(name.to_string(), target.output)
                    })
                    .width(Length::Fill),
                    settings
                        .output
                        .is_some()
                        .then(|| Message::AssignTablet(name.to_string(), None)),
                );
                let rotation = ui::setting_row(
                    "Input rotation",
                    pick_list(
                        ROTATIONS,
                        Some(RotationChoice(settings.rotation)),
                        move |choice| Message::RotateTablet(name.to_string(), choice.0),
                    )
                    .width(Length::Fill),
                    (settings.rotation != Rotation::None)
                        .then(|| Message::RotateTablet(name.to_string(), Rotation::None)),
                );
                [monitor, rotation]
            })
            .collect();
        if rows.is_empty() {
            rows.push(ui::hint("No pen or touch devices connected."));
        }
        ui::section(
            "Pen and touch",
            rows,
            "The monitor each tablet or touchscreen points at. Automatic picks the monitor of the same physical size; choose one here if several are that size or the wrong one is used. Input follows the monitor's rotation by itself; the input rotation is added to that, for a tablet that is turned differently from its monitor.",
        )
    }

    /// What a tablet can be pointed at: automatic, every connected monitor,
    /// and the assigned one if it isn't connected.
    fn tablet_targets(&self, settings: &InputDeviceSettings) -> Vec<TabletTarget> {
        let mut targets = vec![TabletTarget {
            output: None,
            label: "Automatic".into(),
        }];
        targets.extend(self.detected.iter().map(|output| TabletTarget {
            output: Some(output.name.clone()),
            label: output.description(),
        }));
        if let Some(assigned) = &settings.output
            && !self.detected.iter().any(|o| o.name == *assigned)
        {
            targets.push(TabletTarget {
                output: Some(assigned.clone()),
                label: format!("{assigned} (not connected)"),
            });
        }
        targets
    }

    fn card<'a>(&'a self, cfg: &'a Config, name: String) -> Element<'a, Message> {
        let settings = cfg.output_settings(&name);
        let detected = self.detected.iter().find(|o| o.name == name);
        let draft = self.draft(cfg, &name);

        let title = detected.map_or_else(|| name.clone(), DetectedOutput::description);
        let configured = cfg.outputs.contains_key(&name);
        let reset_monitor = ui::icon_button(
            "rotate-ccw",
            "Reset this monitor",
            configured.then(|| Message::ResetMonitor(name.clone())),
        );

        let primary = ui::toggle_row(
            "Primary monitor",
            settings.primary,
            Some({
                let name = name.clone();
                move |on| Message::Primary(name.clone(), on)
            }),
            settings
                .primary
                .then(|| Message::ResetPart(name.clone(), Part::Primary)),
        );

        let mut rates = vec![RefreshChoice(None)];
        if let Some(detected) = detected {
            rates.extend(
                detected
                    .refresh_rates
                    .iter()
                    .map(|r| RefreshChoice(Some(*r))),
            );
        }
        if let Some(rate) = settings.refresh_rate
            && !rates.contains(&RefreshChoice(Some(rate)))
        {
            rates.push(RefreshChoice(Some(rate)));
        }
        let refresh = ui::setting_row(
            "Refresh rate",
            pick_list(rates, Some(RefreshChoice(settings.refresh_rate)), {
                let name = name.clone();
                move |choice| Message::Refresh(name.clone(), choice)
            })
            .width(Length::Fill),
            settings
                .refresh_rate
                .is_some()
                .then(|| Message::ResetPart(name.clone(), Part::Refresh)),
        );

        let position_set = settings.position.is_some() || settings.mirror_of.is_some();
        let position = ui::setting_row(
            "Placement",
            pick_list(POSITION_MODES, Some(draft.mode), {
                let name = name.clone();
                move |mode| Message::Mode(name.clone(), mode)
            })
            .width(Length::Fill),
            (position_set || draft.mode != PositionMode::Auto)
                .then(|| Message::ResetPart(name.clone(), Part::Position)),
        );

        let rotation = ui::setting_row(
            "Rotation",
            pick_list(ROTATIONS, Some(RotationChoice(settings.rotation)), {
                let name = name.clone();
                move |choice| Message::Rotate(name.clone(), choice.0)
            })
            .width(Length::Fill),
            (settings.rotation != Rotation::None)
                .then(|| Message::ResetPart(name.clone(), Part::Rotation)),
        );

        // Without combined workspaces every monitor has its own anyway.
        let combined = cfg.workspaces.mode == WorkspaceMode::Combined;
        let detached = ui::toggle_row(
            if combined {
                "Own workspaces (stays put when the other monitors switch)"
            } else {
                "Own workspaces (only matters with combined workspaces)"
            },
            settings.detached_workspaces,
            combined.then(|| {
                let name = name.clone();
                move |on| Message::Detach(name.clone(), on)
            }),
            settings
                .detached_workspaces
                .then(|| Message::ResetPart(name.clone(), Part::Detached)),
        );

        let mut rows = vec![primary, refresh, rotation, detached, position];
        match draft.mode {
            PositionMode::Auto => {}
            PositionMode::Absolute => {
                let x_name = name.clone();
                let y_name = name.clone();
                rows.push(ui::setting_row(
                    "Position (logical px)",
                    row![
                        text("X"),
                        text_input("x", &draft.x).on_input(move |x| Message::X(x_name.clone(), x)),
                        text("Y"),
                        text_input("y", &draft.y).on_input(move |y| Message::Y(y_name.clone(), y)),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                    None,
                ));
            }
            mode => {
                let label = if mode == PositionMode::Mirror {
                    "Duplicate of"
                } else {
                    "Relative to"
                };
                let others: Vec<&str> = self
                    .detected
                    .iter()
                    .map(|o| o.name.as_str())
                    .filter(|other| *other != name)
                    .collect();
                let placeholder = if others.is_empty() {
                    "other monitor's connector name".to_string()
                } else {
                    format!("other monitor's connector name, e.g. {}", others.join(", "))
                };
                let target_name = name.clone();
                rows.push(ui::setting_row(
                    label,
                    text_input(&placeholder, &draft.target)
                        .on_input(move |t| Message::Target(target_name.clone(), t)),
                    None,
                ));
            }
        }
        if let Some(problem) = draft.problem() {
            rows.push(ui::error(problem));
        }

        column![
            row![text(title).size(17).width(Length::Fill), reset_monitor].align_y(iced::Center),
            container(column(rows).spacing(10))
                .padding(16)
                .width(Length::Fill)
                .style(container::bordered_box),
        ]
        .spacing(8)
        .into()
    }
}

/// A monitor's place on the combined desktop, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where each connected monitor ends up with the configured placements
/// and rotations applied over what the compositor reports now, in the order of
/// `outputs`. Relative placements may refer to each other in any order, so
/// the pass is repeated once per monitor to settle chains.
pub fn effective_rects(outputs: &[DetectedOutput], cfg: &Config) -> Vec<(String, LogicalRect)> {
    let mut rects: HashMap<&str, LogicalRect> = outputs
        .iter()
        .map(|o| {
            let turned = cfg.output_settings(&o.name).rotation.is_sideways() != o.sideways;
            let (width, height) = if turned {
                (o.height, o.width)
            } else {
                (o.width, o.height)
            };
            (
                o.name.as_str(),
                LogicalRect {
                    x: o.x,
                    y: o.y,
                    width,
                    height,
                },
            )
        })
        .collect();
    for _ in outputs {
        for output in outputs {
            let mut rect = rects[output.name.as_str()];
            let settings = cfg.output_settings(&output.name);
            if let Some(target) = &settings.mirror_of {
                if let Some(t) = rects.get(target.as_str()) {
                    (rect.x, rect.y) = (t.x, t.y);
                }
            } else if let Some(position) = &settings.position {
                let target = |name: &String| rects.get(name.as_str()).copied();
                match position {
                    OutputPosition::Absolute { x, y } => (rect.x, rect.y) = (*x, *y),
                    OutputPosition::RightOf { right_of } => {
                        if let Some(t) = target(right_of) {
                            (rect.x, rect.y) = (t.x + t.width, t.y);
                        }
                    }
                    OutputPosition::LeftOf { left_of } => {
                        if let Some(t) = target(left_of) {
                            (rect.x, rect.y) = (t.x - rect.width, t.y);
                        }
                    }
                    OutputPosition::Above { above } => {
                        if let Some(t) = target(above) {
                            (rect.x, rect.y) = (t.x, t.y - rect.height);
                        }
                    }
                    OutputPosition::Below { below } => {
                        if let Some(t) = target(below) {
                            (rect.x, rect.y) = (t.x, t.y + t.height);
                        }
                    }
                }
            }
            rects.insert(output.name.as_str(), rect);
        }
    }
    outputs
        .iter()
        .map(|o| (o.name.clone(), rects[o.name.as_str()]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, x: i32, width: i32, height: i32) -> DetectedOutput {
        DetectedOutput {
            name: name.into(),
            make: String::new(),
            model: String::new(),
            x,
            y: 0,
            width,
            height,
            scale: 1,
            current_refresh: 60_000,
            refresh_rates: vec![60_000],
            sideways: false,
        }
    }

    fn place(cfg: &mut Config, name: &str, position: OutputPosition) {
        cfg.outputs.insert(
            name.into(),
            OutputSettings {
                position: Some(position),
                ..Default::default()
            },
        );
    }

    #[test]
    fn relative_chains_settle_whatever_the_order() {
        let outputs = [
            output("A", 0, 1000, 500),
            output("B", 1000, 800, 600),
            output("C", 1800, 1920, 1080),
        ];
        let mut cfg = Config::default();
        // B is placed relative to A and C relative to B, so C's place is
        // only known once B's is.
        place(
            &mut cfg,
            "B",
            OutputPosition::LeftOf {
                left_of: "A".into(),
            },
        );
        place(&mut cfg, "C", OutputPosition::Below { below: "B".into() });
        let rects: HashMap<String, LogicalRect> =
            effective_rects(&outputs, &cfg).into_iter().collect();
        assert_eq!((rects["B"].x, rects["B"].y), (-800, 0));
        assert_eq!((rects["C"].x, rects["C"].y), (-800, 600));
    }

    #[test]
    fn mirroring_and_absolute_positions_apply() {
        let outputs = [output("A", 0, 1000, 500), output("B", 1000, 1000, 500)];
        let mut cfg = Config::default();
        cfg.outputs.insert(
            "B".into(),
            OutputSettings {
                mirror_of: Some("A".into()),
                ..Default::default()
            },
        );
        let rects = effective_rects(&outputs, &cfg);
        assert_eq!((rects[1].1.x, rects[1].1.y), (0, 0));

        place(&mut cfg, "A", OutputPosition::Absolute { x: 10, y: -20 });
        let rects = effective_rects(&outputs, &cfg);
        assert_eq!((rects[0].1.x, rects[0].1.y), (10, -20));
    }

    #[test]
    fn an_incomplete_placement_leaves_the_monitor_auto_placed() {
        let draft = PositionDraft {
            mode: PositionMode::RightOf,
            target: " ".into(),
            x: String::new(),
            y: String::new(),
        };
        assert_eq!(
            draft.apply(OutputSettings::default()),
            OutputSettings::default()
        );
        assert!(draft.problem().is_some());

        let draft = PositionDraft {
            mode: PositionMode::Absolute,
            target: String::new(),
            x: "-1920".into(),
            y: "x".into(),
        };
        assert_eq!(draft.apply(OutputSettings::default()).position, None);
    }

    #[test]
    fn a_draft_round_trips_every_placement() {
        let placements = [
            OutputSettings::default(),
            OutputSettings {
                mirror_of: Some("eDP-1".into()),
                ..Default::default()
            },
            OutputSettings {
                position: Some(OutputPosition::Above {
                    above: "DP-1".into(),
                }),
                ..Default::default()
            },
            OutputSettings {
                position: Some(OutputPosition::Absolute { x: -5, y: 7 }),
                primary: true,
                ..Default::default()
            },
        ];
        for settings in placements {
            let draft = PositionDraft::of(&settings);
            assert_eq!(draft.apply(settings.clone()), settings);
            assert_eq!(draft.problem(), None);
        }
    }

    #[test]
    fn an_all_default_monitor_is_dropped_from_the_config() {
        let mut cfg = Config::default();
        let mut state = State::default();
        let _ = state.update(&mut cfg, Message::Primary("DP-1".into(), true));
        assert!(cfg.outputs.contains_key("DP-1"));
        let _ = state.update(&mut cfg, Message::Primary("DP-1".into(), false));
        assert!(!cfg.outputs.contains_key("DP-1"));
    }

    #[test]
    fn a_monitor_can_be_detached_from_the_shared_workspaces() {
        let mut cfg = Config::default();
        let mut state = State::default();
        let _ = state.update(&mut cfg, Message::Detach("DP-1".into(), true));
        assert!(cfg.output_settings("DP-1").detached_workspaces);
        let _ = state.update(&mut cfg, Message::ResetPart("DP-1".into(), Part::Detached));
        assert!(!cfg.outputs.contains_key("DP-1"));
    }

    #[test]
    fn a_tablet_can_be_assigned_and_set_back_to_automatic() {
        let mut cfg = Config::default();
        let mut state = State {
            detected: vec![output("DP-1", 0, 1920, 1080)],
            ..Default::default()
        };
        let assign = |target: Option<&str>| {
            Message::AssignTablet("Pen".into(), target.map(str::to_string))
        };
        let _ = state.update(&mut cfg, assign(Some("HDMI-A-1")));
        assert_eq!(
            cfg.input_devices["Pen"].output.as_deref(),
            Some("HDMI-A-1")
        );
        // The assigned monitor stays selectable while it is unplugged.
        let targets: Vec<_> = state
            .tablet_targets(&cfg.input_device_settings("Pen"))
            .into_iter()
            .map(|t| t.output)
            .collect();
        assert_eq!(
            targets,
            [None, Some("DP-1".into()), Some("HDMI-A-1".into())]
        );
        // Its rotation is kept apart from its monitor.
        let rotate = |rotation| Message::RotateTablet("Pen".into(), rotation);
        let _ = state.update(&mut cfg, rotate(Rotation::Half));
        let _ = state.update(&mut cfg, assign(None));
        assert_eq!(cfg.input_devices["Pen"].rotation, Rotation::Half);
        let _ = state.update(&mut cfg, rotate(Rotation::None));
        assert!(cfg.input_devices.is_empty());
    }

    #[test]
    fn a_turned_monitor_is_drawn_turned_once() {
        let mut outputs = [output("A", 0, 1920, 1080)];
        let mut cfg = Config::default();
        let mut state = State::default();
        let _ = state.update(&mut cfg, Message::Rotate("A".into(), Rotation::Quarter));
        let size = |outputs: &[DetectedOutput], cfg: &Config| {
            let rect = effective_rects(outputs, cfg)[0].1;
            (rect.width, rect.height)
        };
        assert_eq!(size(&outputs, &cfg), (1080, 1920));
        // Once the compositor applied it, its size already is the turned one.
        outputs[0].sideways = true;
        (outputs[0].width, outputs[0].height) = (1080, 1920);
        assert_eq!(size(&outputs, &cfg), (1080, 1920));
    }

    #[test]
    fn dropping_a_monitor_stores_an_absolute_position_over_a_mirror() {
        let mut cfg = Config::default();
        let mut state = State::default();
        let _ = state.update(&mut cfg, Message::Mode("DP-1".into(), PositionMode::Mirror));
        let _ = state.update(&mut cfg, Message::Target("DP-1".into(), "eDP-1".into()));
        assert_eq!(cfg.outputs["DP-1"].mirror_of.as_deref(), Some("eDP-1"));
        let _ = state.update(
            &mut cfg,
            Message::Dropped {
                name: "DP-1".into(),
                x: 100,
                y: 0,
            },
        );
        assert_eq!(cfg.outputs["DP-1"].mirror_of, None);
        assert_eq!(
            cfg.outputs["DP-1"].position,
            Some(OutputPosition::Absolute { x: 100, y: 0 })
        );
        assert_eq!(state.draft(&cfg, "DP-1").mode, PositionMode::Absolute);
    }
}

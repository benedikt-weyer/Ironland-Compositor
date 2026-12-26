//! `gui-settings`: a settings window for ironland-compositor's
//! `config.toml`, built with iced.
//!
//! It reads the effective config the way the compositor does
//! (`ironland_config::Config::try_load`: the first file on the search path,
//! merged over the built-in defaults) and saves to the user's own file
//! (`$XDG_CONFIG_HOME/ironland-compositor/config.toml`) through
//! `ironland_config::edit`, which keeps the file's comments and every table
//! this window doesn't manage. The compositor watches that file, so saved
//! changes apply live.

mod diagram;
mod fields;
mod monitors;
mod pages;
mod shortcuts;
mod ui;

use std::collections::HashMap;

use iced::{
    Element, Length, Size, Task, Theme,
    widget::{
        Column, button, column, container, pick_list, row, rule, scrollable, text, text_editor,
        text_input,
    },
    window,
};
use ironland_config::{AppearanceSettings, Config, FullConfig};

use fields::{Choice, Field, Kind, Value};
use pages::{ALL_PAGES, Page};

/// Runs `work` on its own thread and resolves to its result, so a slow
/// command (`wayland-info`, `systemctl`, a file dialog) never blocks the UI.
pub fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    let (sender, receiver) = iced::futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    async move { receiver.await.expect("worker thread panicked") }
}

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("Compositor Settings")
        .theme(App::theme)
        .window(window::Settings {
            size: Size::new(1040.0, 760.0),
            min_size: Some(Size::new(640.0, 420.0)),
            platform_specific: window::settings::PlatformSpecific {
                // Matches the desktop entry, so the shell can find its icon.
                application_id: "ironland-compositor-settings".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .run()
}

#[derive(Debug, Clone)]
enum Units {
    Loading,
    Loaded(Vec<String>),
    Failed(String),
}

struct Status {
    text: String,
    error: bool,
}

struct App {
    page: Page,
    cfg: FullConfig,
    /// What's in the file now (as of loading or the last save), to tell
    /// whether there's anything to save.
    saved: FullConfig,
    defaults: FullConfig,
    /// The text of each edited input, kept while it isn't valid (or not
    /// normalized yet) so typing isn't fought; the config holds the last
    /// valid value.
    drafts: HashMap<Field, String>,
    public_key: text_editor::Content,
    units: Units,
    shortcuts: shortcuts::State,
    monitors: monitors::State,
    status: Status,
    /// Set when the config file exists but doesn't parse: saving is refused
    /// then, since it would replace the user's settings with defaults.
    load_error: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    ShowPage(Page),
    Input(Field, String),
    Toggle(Field, bool),
    Choose(Field, Choice),
    Reset(Field),
    ResetPage,
    PublicKey(text_editor::Action),
    BrowseWallpaper,
    WallpaperPicked(Option<String>),
    ColorSchemeApplied(Result<(), String>),
    UnitsLoaded(Result<Vec<String>, String>),
    PickUnit(String),
    Shortcuts(shortcuts::Message),
    Monitors(monitors::Message),
    Save,
    FontLoaded,
}

impl App {
    fn new() -> (App, Task<Message>) {
        let (config, loaded_from, load_error) = match Config::try_load() {
            Ok((config, path)) => (config, path, None),
            Err(err) => (Config::default(), None, Some(err)),
        };
        let cfg = FullConfig {
            config,
            appearance: AppearanceSettings::load(),
        };
        let status = match (&load_error, &loaded_from) {
            (Some(err), _) => Status {
                text: format!(
                    "Couldn't read the config ({err}). Fix the file by hand and reopen this window; saving is off so your settings aren't replaced with defaults."
                ),
                error: true,
            },
            (None, Some(path)) => Status {
                text: format!("Loaded from {}", path.display()),
                error: false,
            },
            (None, None) => Status {
                text: "No config file yet; showing the built-in defaults.".into(),
                error: false,
            },
        };

        let (monitors, detect) = monitors::State::new();
        let app = App {
            page: Page::Keyboard,
            public_key: text_editor::Content::with_text(
                cfg.config.vm.public_key.as_deref().unwrap_or_default(),
            ),
            shortcuts: shortcuts::State::new(&cfg.config),
            saved: cfg.clone(),
            defaults: FullConfig::default(),
            cfg,
            drafts: HashMap::new(),
            units: Units::Loading,
            monitors,
            status,
            load_error,
        };

        let fonts = iconflow::fonts()
            .iter()
            .map(|font| iced::font::load(font.bytes).map(|_| Message::FontLoaded));
        let units = Task::perform(
            blocking(ironland_config::units::list_user_services),
            Message::UnitsLoaded,
        );
        let tasks = fonts
            .chain([units, detect.map(Message::Monitors)])
            .collect::<Vec<_>>();
        (app, Task::batch(tasks))
    }

    fn theme(&self) -> Theme {
        if self.cfg.appearance.dark_mode {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    fn dirty(&self) -> bool {
        self.cfg != self.saved
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ShowPage(page) => self.page = page,
            Message::Input(field, input) => {
                if let Ok(value) = field.parse(&input) {
                    field.set(&mut self.cfg, value);
                }
                self.drafts.insert(field, input);
            }
            Message::Toggle(field, on) => {
                field.set(&mut self.cfg, Value::Bool(on));
                if field == Field::DarkMode {
                    return apply_color_scheme(on);
                }
            }
            Message::Choose(field, choice) => {
                field.set(&mut self.cfg, Value::Text(choice.value.to_string()))
            }
            Message::Reset(field) => return self.reset(field),
            Message::ResetPage => match self.page {
                Page::Shortcuts => self
                    .shortcuts
                    .reset_page(&mut self.cfg.config, &self.defaults.config),
                Page::Monitors => {
                    self.cfg.config.outputs.clear();
                    self.cfg.config.input_devices.clear();
                    self.monitors.clear_drafts();
                }
                page => {
                    let changed: Vec<Field> = page
                        .fields()
                        .filter(|f| f.differs(&self.cfg, &self.defaults))
                        .collect();
                    return Task::batch(changed.into_iter().map(|f| self.reset(f)));
                }
            },
            Message::PublicKey(action) => {
                let edit = action.is_edit();
                self.public_key.perform(action);
                if edit && let Ok(value) = Field::VmPublicKey.parse(&self.public_key.text()) {
                    Field::VmPublicKey.set(&mut self.cfg, value);
                }
            }
            Message::BrowseWallpaper => {
                return Task::perform(
                    blocking(|| {
                        rfd::FileDialog::new()
                            .set_title("Choose a wallpaper")
                            .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                            .pick_file()
                            .map(|path| path.display().to_string())
                    }),
                    Message::WallpaperPicked,
                );
            }
            Message::WallpaperPicked(Some(path)) => {
                return self.update(Message::Input(Field::Wallpaper, path));
            }
            Message::WallpaperPicked(None) | Message::FontLoaded => {}
            Message::ColorSchemeApplied(result) => {
                if let Err(err) = result {
                    self.status = Status {
                        text: format!("Couldn't set the system colour scheme: {err}"),
                        error: true,
                    };
                }
            }
            Message::UnitsLoaded(result) => {
                self.units = match result {
                    Ok(units) => Units::Loaded(units),
                    Err(err) => Units::Failed(err),
                }
            }
            Message::PickUnit(unit) => return self.update(Message::Input(Field::ShellUnit, unit)),
            Message::Shortcuts(message) => {
                self.shortcuts
                    .update(&mut self.cfg.config, &self.defaults.config, message)
            }
            Message::Monitors(message) => {
                return self
                    .monitors
                    .update(&mut self.cfg.config, message)
                    .map(Message::Monitors);
            }
            Message::Save => {
                if self.load_error.is_some() {
                    return Task::none();
                }
                self.status = match ironland_config::edit::save(&self.cfg) {
                    Ok(path) => {
                        self.saved = self.cfg.clone();
                        Status {
                            text: format!("Saved to {}. Changes apply live.", path.display()),
                            error: false,
                        }
                    }
                    Err(err) => Status {
                        text: format!("Couldn't save: {err}"),
                        error: true,
                    },
                };
            }
        }
        Task::none()
    }

    /// Puts `field` back to its default, including what its input shows.
    fn reset(&mut self, field: Field) -> Task<Message> {
        field.set(&mut self.cfg, field.get(&self.defaults));
        self.drafts.remove(&field);
        match field {
            Field::VmPublicKey => {
                self.public_key = text_editor::Content::with_text(
                    self.cfg.config.vm.public_key.as_deref().unwrap_or_default(),
                );
                Task::none()
            }
            Field::DarkMode => apply_color_scheme(self.cfg.appearance.dark_mode),
            _ => Task::none(),
        }
    }

    fn page_differs(&self, page: Page) -> bool {
        match page {
            Page::Shortcuts => {
                shortcuts::State::page_differs(&self.cfg.config, &self.defaults.config)
            }
            Page::Monitors => {
                !self.cfg.config.outputs.is_empty() || !self.cfg.config.input_devices.is_empty()
            }
            page => page.fields().any(|f| f.differs(&self.cfg, &self.defaults)),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let sidebar = ALL_PAGES.iter().fold(
            column![text("Compositor").size(20), iced::widget::space().height(8)].spacing(4),
            |nav, &page| {
                let style = if page == self.page {
                    button::primary
                } else {
                    button::text
                };
                nav.push(
                    button(row![ui::icon(page.icon()), text(page.title())].spacing(10))
                        .width(Length::Fill)
                        .style(style)
                        .on_press(Message::ShowPage(page)),
                )
            },
        );

        let reset_page = self.page_differs(self.page).then(|| {
            button(row![ui::icon("rotate-ccw"), text("Reset page")].spacing(6))
                .style(button::secondary)
                .on_press(Message::ResetPage)
        });
        let header = row![text(self.page.title()).size(26).width(Length::Fill)]
            .push(reset_page)
            .align_y(iced::Center);

        let content: Element<'_, Message> = match self.page {
            Page::Shortcuts => self
                .shortcuts
                .view(&self.cfg.config, &self.defaults.config)
                .map(Message::Shortcuts),
            Page::Monitors => self.monitors.view(&self.cfg.config).map(Message::Monitors),
            page => self.field_page(page),
        };

        let status = text(&self.status.text)
            .size(13)
            .style(if self.status.error {
                text::danger
            } else {
                text::secondary
            });
        let can_save = self.dirty() && self.load_error.is_none();
        let footer = row![container(status).width(Length::Fill)]
            .push(self.dirty().then(|| text("Unsaved changes").size(13)))
            .push(
                button(row![ui::icon("save"), text("Save")].spacing(6))
                    .style(button::primary)
                    .on_press_maybe(can_save.then_some(Message::Save)),
            )
            .spacing(16)
            .align_y(iced::Center);

        let main = column![
            container(header).padding([20, 28]),
            scrollable(
                container(container(content).max_width(920))
                    .padding(iced::Padding::from([4, 28]).bottom(28))
                    .width(Length::Fill)
            )
            .height(Length::Fill),
            rule::horizontal(1),
            container(footer).padding([12, 28]),
        ];

        row![
            container(sidebar)
                .width(230)
                .height(Length::Fill)
                .padding(16),
            rule::vertical(1),
            main,
        ]
        .into()
    }

    fn field_page(&self, page: Page) -> Element<'_, Message> {
        let sections = page.sections().iter().map(|section| {
            let mut rows: Vec<Element<'_, Message>> = Vec::new();
            for &field in section.fields {
                rows.push(self.field_row(field));
                if field == Field::ShellUnit {
                    rows.extend(self.shell_unit_extras());
                }
            }
            ui::section(section.title, rows, section.hint)
        });
        Column::with_children(sections).spacing(24).into()
    }

    /// Whether `field` can be edited right now (some only matter while
    /// another one is on).
    fn enabled(&self, field: Field) -> bool {
        match field {
            Field::ShellUnit => self.cfg.config.session.start_shell,
            Field::RestoreVms => self.cfg.config.session_restore.enabled,
            _ => true,
        }
    }

    fn field_row(&self, field: Field) -> Element<'_, Message> {
        let reset = field
            .differs(&self.cfg, &self.defaults)
            .then_some(Message::Reset(field));
        let enabled = self.enabled(field);
        let value = field.get(&self.cfg);

        match field.kind() {
            Kind::Toggle => ui::toggle_row(
                field.label(),
                value == Value::Bool(true),
                enabled.then_some(move |on| Message::Toggle(field, on)),
                reset,
            ),
            Kind::Choice(choices) => {
                let selected = match &value {
                    Value::Text(v) => choices.iter().find(|c| c.value == v).copied(),
                    _ => None,
                };
                ui::setting_row(
                    field.label(),
                    pick_list(choices, selected, move |c| Message::Choose(field, c))
                        .width(Length::Fill),
                    reset,
                )
            }
            _ => {
                let draft = self.drafts.get(&field);
                let shown = draft.cloned().unwrap_or_else(|| field.format(&value));
                let problem = draft.and_then(|d| field.parse(d).err());
                let control: Element<'_, Message> = match field {
                    Field::VmPublicKey => text_editor(&self.public_key)
                        .placeholder(field.placeholder())
                        .height(96)
                        .on_action(Message::PublicKey)
                        .into(),
                    _ => {
                        let input = text_input(field.placeholder(), &shown)
                            .on_input_maybe(
                                enabled.then_some(move |input| Message::Input(field, input)),
                            )
                            .style(if problem.is_some() {
                                invalid_input
                            } else {
                                text_input::default
                            });
                        if field == Field::Wallpaper {
                            row![
                                input,
                                button(text("Browse…"))
                                    .style(button::secondary)
                                    .on_press(Message::BrowseWallpaper),
                            ]
                            .spacing(8)
                            .into()
                        } else {
                            input.into()
                        }
                    }
                };
                let row = ui::setting_row(field.label(), control, reset);
                match problem {
                    Some(problem) => column![row, ui::error(problem)].spacing(4).into(),
                    None => row,
                }
            }
        }
    }

    /// Under the shell unit: installed services to pick from, and a warning
    /// when the unit can't be found.
    fn shell_unit_extras(&self) -> Vec<Element<'_, Message>> {
        let session = &self.cfg.config.session;
        if !session.start_shell {
            return Vec::new();
        }
        let typed = self
            .drafts
            .get(&Field::ShellUnit)
            .map_or(session.shell_unit.as_str(), String::as_str);
        let mut extras = Vec::new();
        let warning = match &self.units {
            Units::Loading => None,
            Units::Failed(err) => Some(format!(
                "Couldn't list systemd user services ({err}); type the unit name instead."
            )),
            Units::Loaded(units) => {
                let matches = filter_units(units, typed);
                extras.push(ui::setting_row(
                    "",
                    pick_list(matches, None::<String>, Message::PickUnit)
                        .placeholder(format!("Pick from {} user services…", units.len()))
                        .width(Length::Fill),
                    None,
                ));
                if session.shell_unit.is_empty() {
                    Some("Enter the shell's systemd unit.".to_string())
                } else if !units.contains(&session.shell_unit) {
                    Some("No installed or loaded user service has this name; it will still be started by name.".to_string())
                } else {
                    None
                }
            }
        };
        if let Some(warning) = warning {
            extras.push(ui::error(warning));
        }
        extras
    }
}

fn invalid_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut style = text_input::default(theme, status);
    style.border.color = theme.palette().danger;
    style
}

/// Pushes dark/light mode out to the rest of the desktop right away: the
/// GNOME `color-scheme` setting is what xdg-desktop-portal-gtk reports to
/// apps as `org.freedesktop.appearance color-scheme`. Best effort: without
/// gsettings this just fails with a message.
fn apply_color_scheme(dark: bool) -> Task<Message> {
    Task::perform(
        blocking(move || {
            let scheme = if dark { "prefer-dark" } else { "default" };
            let status = std::process::Command::new("gsettings")
                .args(["set", "org.gnome.desktop.interface", "color-scheme", scheme])
                .status()
                .map_err(|err| format!("running gsettings: {err}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("gsettings exited with {status}"))
            }
        }),
        Message::ColorSchemeApplied,
    )
}

/// The services matching what's typed (case-insensitive substring). Nothing
/// typed, or exactly one service's name (just picked), lists them all, so
/// the list doesn't collapse to one entry after a pick.
fn filter_units(units: &[String], query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || units.iter().any(|u| u.to_lowercase() == query) {
        return units.to_vec();
    }
    units
        .iter()
        .filter(|u| u.to_lowercase().contains(&query))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_filter_narrows_but_shows_all_after_a_pick() {
        let units: Vec<String> = [
            "desktop-shell.service",
            "pipewire.service",
            "Shell2.service",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            filter_units(&units, "SHELL"),
            ["desktop-shell.service", "Shell2.service"]
        );
        assert_eq!(filter_units(&units, " "), units);
        assert_eq!(filter_units(&units, "pipewire.service"), units);
        assert!(filter_units(&units, "nothing").is_empty());
    }

    #[test]
    fn every_icon_exists() {
        let mut names: Vec<&str> = ALL_PAGES.iter().map(|p| p.icon()).collect();
        names.extend(["rotate-ccw", "save", "trash-2", "plus", "refresh-cw"]);
        for name in names {
            assert!(
                iconflow::try_icon(
                    iconflow::Pack::Lucide,
                    name,
                    iconflow::Style::Regular,
                    iconflow::Size::Regular
                )
                .is_ok(),
                "missing Lucide icon {name}"
            );
        }
    }
}

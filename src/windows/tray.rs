use super::{
    Action, Period, ProjectRange, RangeUsage, TITLE,
    appearance::Palette,
    chrome::{Chrome, WindowMode},
    codex_limits::account_switch::Cli,
    composition::{self, Drawn, Look, Part, Reader, Typing},
    currency, dispatch, edge_dock,
    limit_readings::{self, Provider, Quota},
    limit_settings, ordered_rows, profile_json,
    surface::Rect,
    surface_facts::{Facts, period_name},
};
use crate::desktop_locale::{Language, Text, language_of, phrase};
use crate::desktop_look::marks;
use crate::desktop_look::rows::{
    self, card, choices, hero, note, surface, switch_row, undo_switch,
};
use crate::edge_geometry::Edge;
use crate::usage::Tool;
use chrono::Utc;
use eframe::egui::{Context, Ui};
#[cfg(target_os = "linux")]
use native::tray_icon;
use native::{icon_size, light_taskbar, notify};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::fmt::Write;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc::Sender};
use std::time::{Duration, Instant};
use tray_icon::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, MenuItemKind, PredefinedMenuItem,
    Submenu,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[cfg_attr(target_os = "linux", path = "unix/tray.rs")]
#[cfg_attr(target_os = "macos", path = "mac/tray.rs")]
mod native;

const TOOLTIP_LENGTH: usize = 127;
const UNREADABLE: &str = "Could not read saved tray layout.";
const PERIODS: [Period; 3] = [Period::Today, Period::Month, Period::AllTime];
const DISPLAY_PRESETS: [(&str, Layout); 16] = [
    ("Today Tokens", Layout::combined(Period::Today, true, false)),
    ("Today Cost", Layout::combined(Period::Today, false, true)),
    (
        "Today Tokens + Cost",
        Layout::combined(Period::Today, true, true),
    ),
    (
        "Tokens This Month",
        Layout::combined(Period::Month, true, false),
    ),
    (
        "Cost This Month",
        Layout::combined(Period::Month, false, true),
    ),
    (
        "Tokens + Cost This Month",
        Layout::combined(Period::Month, true, true),
    ),
    (
        "Total Tokens",
        Layout::combined(Period::AllTime, true, false),
    ),
    ("Total Cost", Layout::combined(Period::AllTime, false, true)),
    (
        "Total Tokens + Cost",
        Layout::combined(Period::AllTime, true, true),
    ),
    ("AI Tool Limits", Layout::drawing(Drawn::Limits)),
    ("Live rate (tok/s)", Layout::drawing(Drawn::LiveRate)),
    ("Session Limit Bar", Layout::drawing(Drawn::SessionBars)),
    ("Weekly Limit Bar", Layout::drawing(Drawn::WeeklyBars)),
    ("All Tools Limit Bars", Layout::drawing(Drawn::FirstBars)),
    (
        "Lowest Remaining Limit Bar",
        Layout::drawing(Drawn::LowestBars),
    ),
    ("App Icon Only", Layout::ICON),
];

/// Settings names for `DISPLAY_PRESETS`, followed by the custom layout.
pub(super) const DISPLAY_LABELS: [&str; DISPLAY_PRESETS.len() + 1] = [
    "Tokens Today",
    "Cost Today ($1.23)",
    "Tokens + Cost Today",
    "Tokens This Month",
    "Cost This Month ($1.23)",
    "Tokens + Cost This Month",
    "Tokens Total",
    "Cost Total ($8.28)",
    "Tokens + Cost Total",
    Drawn::PRESETS[0].1,
    Drawn::PRESETS[1].1,
    Drawn::PRESETS[2].1,
    Drawn::PRESETS[3].1,
    Drawn::PRESETS[4].1,
    Drawn::PRESETS[5].1,
    "Icon only",
    "Custom…",
];

const BADGE: &str = "Show Token Monitor badge on provider icons";

/// How the app uses the tray. Tray-only mode needs the icon.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Presence {
    pub(super) show_icon: bool,
    pub(super) tray_only: bool,
}

impl Default for Presence {
    fn default() -> Self {
        Self {
            show_icon: true,
            tray_only: false,
        }
    }
}

impl Presence {
    fn normalized(self) -> Self {
        Self {
            tray_only: self.tray_only && self.show_icon,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Layout {
    #[serde(deserialize_with = "profile_json::read_known")]
    pub(super) period: Period,
    tokens: bool,
    cost: bool,
    by_tool: bool,
    pub(super) quota: bool,
    /// Draws the icon and replaces the usage and quota rows.
    #[serde(
        deserialize_with = "composition::known_drawn",
        skip_serializing_if = "Option::is_none"
    )]
    drawn: Option<Drawn>,
    /// Whether the provider logos carry the mark of the app.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    badge: bool,
}

/// What a profile without a saved layout has. Earlier versions started with it, so it stays.
impl Default for Layout {
    fn default() -> Self {
        Self::combined(Period::Today, true, true)
    }
}

impl Layout {
    /// The app icon without readouts.
    const ICON: Self = Self::combined(Period::Today, false, false);
    /// What a new profile starts with: the app icon, and today's tokens beside it in a menu bar.
    const NEW: Self = Self::combined(Period::Today, cfg!(target_os = "macos"), false);

    const fn combined(period: Period, tokens: bool, cost: bool) -> Self {
        Self {
            period,
            tokens,
            cost,
            by_tool: false,
            quota: false,
            drawn: None,
            badge: false,
        }
    }

    const fn drawing(drawn: Drawn) -> Self {
        Self {
            drawn: Some(drawn),
            ..Self::combined(Period::Today, false, false)
        }
    }

    fn display_preset(self) -> Option<usize> {
        if self.drawn.is_some() {
            let same = |(_, preset): &(&str, Self)| preset.drawn == self.drawn;
            return DISPLAY_PRESETS.iter().position(same);
        }
        if self.quota || (self.by_tool && self.shows_usage()) {
            return None;
        }
        if !self.shows_usage() {
            return Some(DISPLAY_PRESETS.len() - 1);
        }
        DISPLAY_PRESETS
            .iter()
            .position(|(_, preset)| preset.with_badge(self.badge) == self)
    }

    fn with_badge(self, badge: bool) -> Self {
        Self { badge, ..self }
    }

    pub(super) fn shows_usage(self) -> bool {
        self.tokens || self.cost
    }

    pub(super) fn readouts(
        self,
        language: Language,
        usage: RangeUsage<'_>,
        currency: currency::Display,
        quota: Option<&Quota>,
        show_used: bool,
    ) -> Vec<String> {
        let mut rows = Vec::new();
        if self.shows_usage() {
            let period = language.text(self.period.title());
            if self.by_tool {
                let totals = usage.totals.unwrap_or_else(crate::usage::empty_tool_counts);
                for (tool, tokens) in Tool::ALL.into_iter().zip(totals) {
                    if !tool.is_core() && tokens == 0 {
                        continue;
                    }
                    let price = usage.pricing.map(|report| {
                        let row = report.tools.get(&tool).copied().unwrap_or_default();
                        (row.cost_usd, u128::from(row.unpriced_tokens))
                    });
                    rows.push(self.usage_row(
                        language,
                        format!("{period} · {}", tool.name()),
                        usage.totals.map(|_| tokens),
                        price,
                        currency,
                    ));
                }
            } else {
                rows.push(self.usage_row(
                    language,
                    period.into(),
                    usage.tokens(),
                    usage.pricing.map(|report| report.pricing_totals()),
                    currency,
                ));
            }
        }
        if self.quota {
            let mut row = String::from(language.phrase("Codex quota"));
            let mut windows = quota.into_iter().flat_map(Quota::account).peekable();
            if windows.peek().is_none() {
                let _ = write!(row, " · {}", language.phrase("Unavailable"));
            }
            for window in windows {
                let _ = write!(row, " · {}", window.brief(language, show_used));
            }
            if quota.is_some_and(|quota| quota.stale) {
                let _ = write!(row, " · {}", language.phrase("Stale"));
            }
            rows.push(row);
        }
        rows
    }

    /// The short text beside the icon in the menu bar of a Mac.
    #[cfg(any(target_os = "macos", test))]
    fn title(
        self,
        compact: crate::desktop_ui::Compact,
        usage: &RangeUsage<'_>,
        currency: currency::Display,
    ) -> String {
        if !self.shows_usage() || self.by_tool {
            return String::new();
        }
        let tokens = usage.tokens();
        let count = tokens.map(|tokens| compact.tray_count(tokens));
        let price = usage.pricing.map(crate::usage::ModelReport::pricing_totals);
        let cost = tokens.zip(price).map(|(tokens, (usd, unpriced))| {
            currency.localized_cost(compact.language, usd, tokens, unpriced)
        });
        let wanted = [(self.tokens, count), (self.cost, cost)];
        let shown = wanted.into_iter().filter(|(wanted, _)| *wanted);
        shown
            .map(|(_, text)| text.unwrap_or_else(|| "—".to_owned()))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn usage_row(
        self,
        language: Language,
        mut label: String,
        tokens: Option<u128>,
        price: Option<(f64, u128)>,
        currency: currency::Display,
    ) -> String {
        if self.tokens {
            let tokens = tokens.map(|count| {
                let count = language.count(count);
                language.fill("{count} tokens", &[("count", &count)])
            });
            let unavailable = language.text(Text::UsageUnavailable);
            let _ = write!(label, " · {}", tokens.as_deref().unwrap_or(unavailable));
        }
        if self.cost {
            if let (Some(tokens), Some((usd, unpriced))) = (tokens, price) {
                let formatted = currency.reported_cost(language, usd, tokens, unpriced);
                let _ = write!(label, " · {formatted}");
            } else {
                let _ = write!(label, " · {}", language.text(Text::CostUnavailable));
            }
        }
        label
    }
}

/// What `tray-layout.json` holds. `items` is the custom icon.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Saved {
    #[serde(flatten)]
    layout: Layout,
    #[serde(
        default,
        deserialize_with = "composition::read_items",
        skip_serializing_if = "Option::is_none"
    )]
    items: Option<Vec<composition::Item>>,
}

fn read_layout(path: &Path) -> io::Result<Saved> {
    let mut saved: Saved = profile_json::read(path)?;
    if !PERIODS.contains(&saved.layout.period) {
        saved.layout.period = Period::Today;
    }
    Ok(saved)
}

pub(super) struct Settings {
    path: PathBuf,
    pub(super) saved: Layout,
    items: Option<Vec<composition::Item>>,
    unreadable: bool,
    message: Option<&'static str>,
    typing: Typing,
    presence_path: PathBuf,
    presence: Presence,
    presence_unreadable: bool,
    presence_message: Option<&'static str>,
}

impl Settings {
    /// `new_profile` says that no version has used the profile yet.
    pub(super) fn open(root: &Path, new_profile: bool) -> Self {
        let path = root.join("tray-layout.json");
        let (saved, message) = match read_layout(&path) {
            Ok(_) if new_profile && !path.exists() => {
                let saved = Saved {
                    layout: Layout::NEW,
                    items: None,
                };
                // The next start finds a used profile, so it needs the file.
                let written = profile_json::write(&path, &saved);
                let failed = written.err().map(|_| "Could not save the tray layout.");
                (saved, failed)
            }
            Ok(layout) => (layout, None),
            Err(_) => (Saved::default(), Some(UNREADABLE)),
        };
        let unreadable = message == Some(UNREADABLE);
        let presence_path = root.join("tray-presence.json");
        let (presence, presence_message) = match profile_json::read::<Presence>(&presence_path) {
            Ok(presence) => (presence.normalized(), None),
            Err(_) => (
                Presence::default(),
                Some("Could not read the tray icon settings."),
            ),
        };
        Self {
            path,
            saved: saved.layout,
            items: saved.items,
            unreadable,
            message,
            typing: Typing::default(),
            presence_path,
            presence,
            presence_unreadable: presence_message.is_some(),
            presence_message,
        }
    }

    fn save_presence(&mut self, presence: Presence) -> bool {
        let presence = presence.normalized();
        if presence == self.presence && !self.presence_unreadable {
            return true;
        }
        let unreadable = &mut self.presence_unreadable;
        let result = profile_json::save(
            &self.presence_path,
            &presence,
            unreadable,
            profile_json::read,
        );
        let Ok(saved) = result else {
            self.presence_message = Some("Could not save the tray icon settings.");
            return false;
        };
        let (loaded, message) = saved.outcome();
        let written = loaded.is_none();
        self.presence_message = message;
        self.presence = loaded.map_or(presence, Presence::normalized);
        written
    }

    fn label(&self) -> &'static str {
        let preset = self.saved.display_preset();
        DISPLAY_LABELS[preset.unwrap_or(DISPLAY_PRESETS.len())]
    }

    fn wants(&self) -> [bool; 3] {
        if !self.presence.show_icon {
            return [false; 3];
        }
        let layout = self.saved;
        let mut wanted = layout
            .drawn
            .map_or([false; 3], |drawn| drawn.wants(&self.items()));
        wanted[0] |= layout.quota;
        wanted
    }

    fn items(&self) -> Vec<composition::Item> {
        self.items.clone().unwrap_or_else(composition::first_items)
    }

    fn ui(
        &mut self,
        ui: &mut Ui,
        lines: &[String],
        parts: &[Part],
        quotas: &[Quota],
        sampled: bool,
    ) -> bool {
        let previous = (self.saved, self.items.clone());
        let (mut next, mut items) = previous.clone();
        let mut chosen = false;
        let preset = |layout: Layout| layout.display_preset().unwrap_or(DISPLAY_PRESETS.len());
        let (mut index, first) = (preset(self.saved), preset(Layout::NEW));
        let name = |index: usize| DISPLAY_LABELS[index];
        let all = 0..DISPLAY_LABELS.len();
        if rows::undo_menu(ui, "Tray text", &mut index, all, name, first) {
            chosen = true;
            next = DISPLAY_PRESETS.get(index).map_or(
                Layout {
                    drawn: Some(Drawn::Custom),
                    ..next
                },
                |(_, layout)| layout.with_badge(next.badge),
            );
        }
        let look = match next.badge {
            true => Look::badged_card,
            false => Look::on_card,
        };
        let preview_title = if sampled {
            "Sample quota readings"
        } else {
            "Live preview"
        };
        if next.display_preset().is_none() {
            if let Some(edited) = composition::editor(
                ui,
                "tray-items",
                preview_title,
                &self.items(),
                parts,
                quotas,
                look,
            ) {
                items = Some(edited);
            }
            note(
                ui,
                "The tray icon is small, so one to three items work best.",
            );
            undo_switch(ui, BADGE, &mut next.badge, Layout::NEW.badge);
            rows::rule(ui);
            note(ui, "Tooltip and menu");
            let periods = PERIODS.map(|period| (period, period_name(period)));
            chosen |= choices(ui, "Usage range", &mut next.period, &periods);
            switch_row(ui, "Show tokens", &mut next.tokens);
            switch_row(ui, "Show estimated cost", &mut next.cost);
            ui.add_enabled_ui(next.shows_usage(), |ui| {
                let layouts = [(false, "Combined"), (true, "By tool")];
                chosen |= choices(ui, "Usage layout", &mut next.by_tool, &layouts);
            });
            switch_row(ui, "Show Codex quota", &mut next.quota);
            if next.quota {
                note(
                    ui,
                    "Shows the newest reading from Codex Limits or from local sessions. Values expire after a few minutes or when the limit window resets.",
                );
            }
            if (next.with_badge(previous.0.badge), &items) != (previous.0, &previous.1) {
                // An edited layout stays custom when its rows match a preset.
                next.drawn = Some(Drawn::Custom);
            }
        }
        if (next, &items) != (previous.0, &previous.1) || (self.unreadable && chosen) {
            if !self.unreadable && items != self.items && self.typing.wait(ui.ctx()) {
                (self.saved, self.items) = (next, items);
            } else {
                self.save_with(next, items);
            }
        }
        if let Some(message) = self.message {
            ui.label(phrase(ui, message));
        }
        if self.saved.drawn != Some(Drawn::Custom) {
            // The texts of an earlier version stand beside the icon.
            let parts = if self.saved.drawn.is_some() {
                parts
            } else {
                &[]
            };
            if composition::preview(ui, "tray", preview_title, parts, composition::fit, look) {
                self.save(Layout {
                    drawn: Some(Drawn::Custom),
                    ..self.saved
                });
            }
            if self.saved.drawn.is_none() && !lines.is_empty() {
                ordered_rows::strip(ui, |ui| {
                    for line in lines {
                        ui.label(line);
                    }
                });
            }
            let mut badge = self.saved.badge;
            undo_switch(ui, BADGE, &mut badge, Layout::NEW.badge);
            if badge != self.saved.badge {
                self.save(Layout {
                    badge,
                    ..self.saved
                });
            }
        }
        note(
            ui,
            "Hover over the tray icon for a quick view. Right-click it for every row.",
        );
        (self.saved, &self.items) != (previous.0, &previous.1)
    }

    fn save(&mut self, layout: Layout) -> bool {
        self.save_with(layout, self.items.clone())
    }

    fn save_with(&mut self, layout: Layout, items: Option<Vec<composition::Item>>) -> bool {
        self.typing.take();
        let layout = Saved { layout, items };
        let result =
            profile_json::save_items(&self.path, &layout, &mut self.unreadable, read_layout);
        let Ok((loaded, message)) = result else {
            self.message = Some("Could not save the tray layout.");
            return false;
        };
        let written = loaded.is_none();
        self.message = message;
        let saved = loaded.unwrap_or(layout);
        (self.saved, self.items) = (saved.layout, saved.items);
        written
    }

    fn apply_display(&mut self, layout: Layout) -> bool {
        let previous = self.saved;
        let current = previous.display_preset() == layout.display_preset();
        if self.unreadable || !current {
            self.save(layout.with_badge(previous.badge));
        }
        self.saved != previous
    }
}

/// What an entry says. The pages are called what their own tabs are.
#[derive(Clone, Copy)]
enum Label {
    Page(Text),
    Phrase(&'static str),
}

impl Label {
    fn text(self, language: Language) -> &'static str {
        match self {
            Self::Page(name) => language.text(name),
            Self::Phrase(text) => language.phrase(text),
        }
    }
}

/// A menu inside the menu. macOS makes them only on the main thread, where no test runs, so its
/// tests go without.
struct Group(Option<Submenu>);

impl Group {
    fn new(text: &str) -> Self {
        let made = cfg!(not(all(test, target_os = "macos")));
        Self(made.then(|| Submenu::new(text, true)))
    }

    fn append(&self, item: &dyn IsMenuItem) -> tray_icon::menu::Result<()> {
        self.0.as_ref().map_or(Ok(()), |menu| menu.append(item))
    }

    fn join(&self, menu: &Menu) -> tray_icon::menu::Result<()> {
        self.0.as_ref().map_or(Ok(()), |own| menu.append(own))
    }
}

struct MenuCommands {
    labels: Vec<(MenuItemKind, Label)>,
    refresh: MenuItem,
    views: Group,
    /// Shown for a season, with the year.
    dashboard: MenuItem,
    recap: (MenuItem, Option<i32>),
    accounts: [AccountGroup; 2],
    display: Group,
    displays: Vec<CheckMenuItem>,
    window: Group,
    /// `None` is the tray-only window.
    window_checks: Vec<(CheckMenuItem, Option<WindowMode>)>,
    dock: Group,
    dock_checks: Vec<(CheckMenuItem, edge_dock::Shortcut)>,
    version: MenuItem,
    settings: MenuItem,
    restart_plugins: MenuItem,
    quit: MenuItem,
    /// The menu that the icon has now.
    root: RefCell<Option<Menu>>,
}

/// The accounts that a CLI can use, when there are several.
struct AccountGroup {
    cli: Cli,
    menu: Group,
    items: Vec<CheckMenuItem>,
    shown: AccountMenu,
}

/// The accounts that a CLI on this computer can use, as the menu shows them.
#[derive(Default, PartialEq)]
pub(super) struct AccountMenu {
    /// The slot of an account that can be chosen, its name, and whether the CLI uses it.
    pub(super) accounts: Vec<(Option<u64>, String, bool)>,
    pub(super) switching: bool,
}

/// The default profile and every one that can be added.
const ACCOUNT_ITEMS: usize = 17;

/// The place of the recap, after the Dashboard.
const RECAP: usize = 3;

enum MenuAction {
    Route(fn() -> Action),
    Display(Layout),
    Dock(edge_dock::Shortcut),
    Window(Option<WindowMode>),
    Account(Cli, usize),
}

impl MenuAction {
    fn action(&self) -> Action {
        match self {
            Self::Route(route) => route(),
            Self::Display(layout) => Action::TrayDisplay(*layout),
            Self::Dock(shortcut) => Action::TrayDock(*shortcut),
            Self::Window(mode) => Action::TrayWindow(*mode),
            Self::Account(cli, place) => Action::TrayAccount(*cli, *place),
        }
    }
}

impl AccountGroup {
    fn several(&self) -> bool {
        self.shown.accounts.len() > 1
    }
}

impl MenuCommands {
    fn new() -> tray_icon::menu::Result<(Self, Vec<(MenuId, MenuAction)>)> {
        use Label::{Page, Phrase};
        use edge_dock::{Shortcut, Visibility};
        let (mut callbacks, mut labels) = (Vec::new(), Vec::new());
        let mut item = |label: Label, action: fn() -> Action| {
            let item = MenuItem::new(label.text(Language::English), true, None);
            callbacks.push((item.id().clone(), MenuAction::Route(action)));
            labels.push((item.kind(), label));
            item
        };
        let refresh = item(Phrase("Refresh Now"), || Action::RefreshTray);
        let settings = item(Phrase("Settings…"), || Action::Settings);
        let restart_plugins = item(Phrase("Restart without plugins"), || {
            Action::RestartWithoutPlugins
        });
        let quit = item(Phrase("Quit Token Monitor"), || Action::Quit);
        let recap = item(Phrase("{year} Recap"), || Action::Recap);
        let dashboard = item(Page(Text::Dashboard), || Action::Dashboard);
        // It only says which version runs.
        let version = item(Phrase("Version {version}"), || Action::Settings);
        version.set_enabled(false);
        let pages = [
            item(Page(Text::Home), || Action::Show),
            item(Page(Text::Projects), || {
                Action::Projects(ProjectRange::Today)
            }),
            item(Page(Text::Sessions), || Action::Sessions),
            item(Page(Text::Limits), || Action::Limits),
            item(Page(Text::DashboardDevices), || Action::Devices),
            item(Page(Text::Trends), || Action::Trends),
            item(Page(Text::Status), || Action::ProviderStatus),
        ];
        let mut submenu = |label: Label| {
            let menu = Group::new(label.text(Language::English));
            labels.extend(menu.0.as_ref().map(|menu| (menu.kind(), label)));
            menu
        };
        let mut commands = Self {
            refresh,
            views: submenu(Phrase("Open View")),
            dashboard,
            recap: (recap, None),
            root: RefCell::default(),
            version,
            accounts: Cli::ALL.map(|cli| AccountGroup {
                cli,
                menu: Group::new(cli.label()),
                items: Vec::new(),
                shown: AccountMenu::default(),
            }),
            display: submenu(Phrase("Tray Display")),
            displays: Vec::new(),
            window: submenu(Phrase("Window Presentation")),
            window_checks: Vec::new(),
            dock: submenu(Page(Text::EdgeDock)),
            dock_checks: Vec::new(),
            settings,
            restart_plugins,
            quit,
            labels: Vec::new(),
        };
        for page in &pages {
            commands.views.append(page)?;
        }
        for group in &mut commands.accounts {
            for place in 0..ACCOUNT_ITEMS {
                let item = CheckMenuItem::new("", true, false, None);
                callbacks.push((item.id().clone(), MenuAction::Account(group.cli, place)));
                group.items.push(item);
            }
        }
        let mut check = |menu: &Group, label, action| {
            let check = CheckMenuItem::new(label, true, false, None);
            menu.append(&check)?;
            callbacks.push((check.id().clone(), action));
            labels.push((check.kind(), Phrase(label)));
            tray_icon::menu::Result::Ok(check)
        };
        let displays = DISPLAY_PRESETS.map(|(label, layout)| (label, MenuAction::Display(layout)));
        let custom = MenuAction::Route(|| Action::SettingsTray);
        for (label, action) in displays.into_iter().chain([("Custom", custom)]) {
            let item = check(&commands.display, label, action)?;
            commands.displays.push(item);
        }
        for (mode, label) in [
            (None, "Tray Popover"),
            (Some(WindowMode::Floating), "Floating Above Apps"),
            (Some(WindowMode::Normal), "Normal Window"),
            (Some(WindowMode::Desktop), "Desktop Pinned"),
        ] {
            let item = check(&commands.window, label, MenuAction::Window(mode))?;
            commands.window_checks.push((item, mode));
        }
        for (separator, label, shortcut) in [
            (false, "Show Edge Dock", Shortcut::Toggle),
            (true, "Auto-hide", Shortcut::Mode(Visibility::AutoHide)),
            (false, "Always visible", Shortcut::Mode(Visibility::Always)),
            (
                false,
                "Fullscreen auto-hide",
                Shortcut::Mode(Visibility::AlwaysExceptFullScreen),
            ),
            (true, "Left", Shortcut::Side(Edge::Left)),
            (false, "Right", Shortcut::Side(Edge::Right)),
            (false, "Top", Shortcut::Side(Edge::Top)),
            (false, "Bottom", Shortcut::Side(Edge::Bottom)),
        ] {
            if separator {
                commands.dock.append(&PredefinedMenuItem::separator())?;
            }
            let item = check(&commands.dock, label, MenuAction::Dock(shortcut))?;
            commands.dock_checks.push((item, shortcut));
        }
        commands.labels = labels;
        Ok((commands, callbacks))
    }

    /// Renames the entries in place, so an open menu keeps its commands and checks.
    fn translate(&self, language: Language, refreshing: bool) {
        let year = self
            .recap
            .1
            .map_or_else(String::new, |year| year.to_string());
        for (item, label) in &self.labels {
            let text = label.text(language).replace("{year}", &year);
            let text = text.replace("{version}", env!("CARGO_PKG_VERSION"));
            match item {
                MenuItemKind::MenuItem(item) => item.set_text(text),
                MenuItemKind::Submenu(menu) => menu.set_text(text),
                MenuItemKind::Check(check) => check.set_text(text),
                MenuItemKind::Predefined(_) | MenuItemKind::Icon(_) => {}
            }
        }
        if refreshing {
            self.refresh.set_text(language.phrase("Refreshing…"));
        }
        self.refresh.set_enabled(!refreshing);
    }

    fn sync_display(&self, layout: Layout) {
        let selected = layout.display_preset().unwrap_or(DISPLAY_PRESETS.len());
        for (index, item) in self.displays.iter().enumerate() {
            item.set_checked(index == selected);
        }
    }

    fn sync_window_mode(&self, mode: Option<WindowMode>) {
        for (item, choice) in &self.window_checks {
            if item.is_checked() != (*choice == mode) {
                item.set_checked(*choice == mode);
            }
        }
    }

    fn sync_dock(&self, dock: &edge_dock::Dock) {
        for (item, shortcut) in &self.dock_checks {
            let checked = dock.checked(*shortcut);
            if item.is_checked() != checked {
                item.set_checked(checked);
            }
        }
    }

    /// Puts the season's recap after the Dashboard in the open menu. Returns whether it needs its text.
    fn sync_recap(&mut self, year: Option<i32>) -> bool {
        let (item, shown) = &mut self.recap;
        let previous = std::mem::replace(shown, year);
        if let Some(root) = &*self.root.borrow() {
            match (previous, year) {
                (None, Some(_)) => _ = root.insert(item, RECAP),
                (Some(_), None) => _ = root.remove(item),
                _ => (),
            }
        }
        previous != year
    }

    /// Shows the accounts of a CLI in the open menu once there are two.
    fn sync_accounts(&mut self, cli: Cli, shown: AccountMenu, language: Language) {
        let earlier = self.accounts[..cli as usize].iter();
        let earlier = earlier.filter(|group| group.several()).count();
        let place = RECAP + usize::from(self.recap.1.is_some()) + earlier;
        let group = &mut self.accounts[cli as usize];
        if group.shown == shown {
            // Choosing one checks it at once, also when it was the one before.
            for (item, account) in group.items.iter().zip(&shown.accounts) {
                if item.is_checked() != account.2 {
                    item.set_checked(account.2);
                }
            }
            return;
        }
        let Some(menu) = &group.menu.0 else {
            group.shown = shown;
            return;
        };
        let counts = [&group.shown, &shown].map(|shown| shown.accounts.len().min(ACCOUNT_ITEMS));
        let [before, now] = counts;
        for item in group.items.iter().take(before).skip(now) {
            let _ = menu.remove(item);
        }
        for (place, (item, account)) in group.items.iter().zip(&shown.accounts).enumerate() {
            item.set_text(menu_text(&account.1));
            item.set_checked(account.2);
            item.set_enabled(!shown.switching);
            if place >= before {
                let _ = menu.append(item);
            }
        }
        let current = shown.accounts.iter().find(|account| account.2);
        let provider = cli.label();
        menu.set_text(match current {
            Some(account) => menu_text(&format!("{provider} · {}", account.1)),
            None => language.fill("{provider} Account", &[("provider", &provider)]),
        });
        if let Some(root) = &*self.root.borrow() {
            match (before > 1, now > 1) {
                (false, true) => _ = root.insert(menu, place),
                (true, false) => _ = root.remove(menu),
                _ => (),
            }
        }
        group.shown = shown;
    }

    fn menu(&self, rows: &[MenuItem]) -> tray_icon::menu::Result<Menu> {
        let menu = Menu::new();
        menu.append(&self.refresh)?;
        self.views.join(&menu)?;
        menu.append(&self.dashboard)?;
        if self.recap.1.is_some() {
            menu.append(&self.recap.0)?;
        }
        for group in self.accounts.iter().filter(|group| group.several()) {
            group.menu.join(&menu)?;
        }
        menu.append(&PredefinedMenuItem::separator())?;
        self.display.join(&menu)?;
        self.window.join(&menu)?;
        if crate::windows::system::has_small_windows() {
            self.dock.join(&menu)?;
        }
        menu.append(&PredefinedMenuItem::separator())?;
        for row in rows {
            menu.append(row)?;
        }
        if !rows.is_empty() {
            menu.append(&PredefinedMenuItem::separator())?;
        }
        menu.append(&self.version)?;
        menu.append(&self.settings)?;
        menu.append(&self.restart_plugins)?;
        menu.append(&self.quit)?;
        self.root.replace(Some(menu.clone()));
        Ok(menu)
    }
}

/// A name as it is. A single `&` underlines the letter behind it, except on Linux.
fn menu_text(name: &str) -> String {
    let and = if cfg!(target_os = "linux") { "&" } else { "&&" };
    name.replace('&', and)
}

/// Everything besides the readings that changes what the tray shows.
#[derive(Clone, Copy, PartialEq)]
struct Style {
    language: Language,
    refreshing: bool,
    currency: currency::Display,
    show_used: bool,
    preview: bool,
    /// The colours and the icon's size.
    drawing: (Look, i32),
}

/// The picture in the tray. Without anything to show it is the app icon.
#[derive(Default)]
struct Image {
    shown: Option<(Vec<Part>, Look, i32)>,
    /// When to offer a picture again that Windows didn't take. It waits for a frame that is
    /// drawn anyway.
    retry: Option<Instant>,
}

impl Image {
    /// The icon for this content, or `None` when the tray already has it.
    fn next(&mut self, parts: &[Part], (look, size): (Look, i32)) -> Option<Icon> {
        let wanted = Some((parts.to_vec(), look, size));
        if wanted == self.shown && self.retry.is_none() {
            return None;
        }
        self.retry = None;
        self.shown = wanted;
        // Only the menu bar of a Mac has room for a wide picture.
        let picture = if cfg!(target_os = "macos") {
            composition::picture(parts, size, look)
        } else {
            composition::fit(parts, size, look)
        };
        let Some(picture) = picture else {
            return app_icon(size, look.ink == eframe::egui::Color32::BLACK).ok();
        };
        let (width, height) = (picture.width as u32, picture.height as u32);
        Icon::from_rgba(picture.pixels.into_flattened(), width, height).ok()
    }
}

fn app_icon(size: i32, light: bool) -> Result<Icon, tray_icon::BadIcon> {
    // The icons in the menu bar of a Mac have no tile.
    #[cfg(target_os = "macos")]
    let pixels = {
        use eframe::egui::Color32;
        let ink = if light {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        marks::sign_icon(size as u16, ink)
    };
    #[cfg(not(target_os = "macos"))]
    let pixels = marks::app_icon(size as u16, light);
    Icon::from_rgba(pixels, size as u32, size as u32)
}

/// The taskbar's colours and its icon size in pixels.
fn taskbar(palette: Palette) -> (Look, i32) {
    (Look::on_taskbar(palette, light_taskbar()), icon_size())
}

pub(super) struct Surface {
    /// Tests run without one.
    icon: Option<TrayIcon>,
    commands: MenuCommands,
    readouts: Vec<MenuItem>,
    /// The refresh from the menu that still runs, from [`crate::usage::Collector::refresh`].
    pub(super) refreshing: Option<u64>,
    /// An account was chosen in the menu or on the Edge Dock, and its switch still runs.
    pub(super) asked_switch: [bool; 2],
    settings: Settings,
    image: Image,
    /// The tray drawing and the default source for its preview.
    parts: Vec<Part>,
    /// Sample quota drawing while the tray editor is on screen.
    preview: Option<Vec<Part>>,
    last_style: Option<Style>,
    /// The colours and size of the icon, as Windows had them the last time.
    drawing: Option<(Palette, (Look, i32))>,
    expiry: Option<Instant>,
    tooltip_retry: Option<Instant>,
    dirty: bool,
    pub(super) rows: Vec<String>,
    #[cfg(target_os = "macos")]
    title: String,
}

impl Surface {
    pub(super) fn new(
        ctx: &Context,
        sender: &Sender<Action>,
        root: &Path,
        new_profile: bool,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (commands, callbacks) = MenuCommands::new()?;
        let settings = Settings::open(root, new_profile);
        commands.sync_display(settings.saved);

        let icon = if cfg!(test) {
            None
        } else {
            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(commands.menu(&[])?))
                .with_menu_on_left_click(false)
                .with_tooltip(TITLE)
                .with_icon(app_icon(icon_size(), light_taskbar())?);
            Some(icon.build()?)
        };
        if let Some(icon) = icon.as_ref().filter(|_| !settings.presence.show_icon) {
            let _ = icon.set_visible(false);
        }
        #[cfg(target_os = "linux")]
        {
            let window = ctx.clone();
            tray_icon::on_panel_change(move || window.request_repaint());
        }
        let menu_ctx = ctx.clone();
        let menu_sender = sender.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some((_, action)) = callbacks.iter().find(|(id, _)| *id == event.id) {
                dispatch(&menu_sender, &menu_ctx, action.action());
            }
        })));
        let tray_ctx = ctx.clone();
        let tray_sender = sender.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                dispatch(&tray_sender, &tray_ctx, Action::Toggle);
            }
        }));
        Ok(Self {
            icon,
            commands,
            readouts: Vec::new(),
            refreshing: None,
            asked_switch: [false; 2],
            settings,
            image: Image::default(),
            parts: Vec::new(),
            preview: None,
            last_style: None,
            drawing: None,
            expiry: None,
            tooltip_retry: None,
            dirty: true,
            rows: Vec::new(),
            #[cfg(target_os = "macos")]
            title: String::new(),
        })
    }

    pub(super) fn is_registered(&self) -> bool {
        self.icon.as_ref().and_then(TrayIcon::rect).is_some()
    }

    /// Whether no panel of the desktop shows the icon, although it should be there.
    pub(super) fn is_missing(&self) -> bool {
        self.icon.as_ref().is_some_and(native::is_missing)
    }

    /// The icon's place on the screen, in physical pixels.
    pub(super) fn icon_bounds(&self) -> Option<Rect> {
        native::bounds(self.icon.as_ref()?)
    }

    pub(super) fn presence(&self) -> Presence {
        self.settings.presence
    }

    pub(super) fn set_presence(&mut self, presence: Presence) -> bool {
        let shown = self.presence().show_icon;
        let saved = self.settings.save_presence(presence);
        let show = self.presence().show_icon;
        if show != shown {
            if let Some(icon) = &self.icon {
                let _ = icon.set_visible(show);
            }
            // Windows doesn't take a tooltip for a hidden icon.
            self.tooltip_retry = show.then(Instant::now);
            self.invalidate();
        }
        saved
    }

    /// Reports a scan. A refresh from the menu says in a notification that it failed, because
    /// no window has to be open. Other refreshes never do.
    pub(super) fn scanned(&mut self, language: Language, refresh: u64, error: Option<&str>) {
        if let Some(error) = self.settle(refresh, error)
            && let Some(icon) = &self.icon
        {
            let title = language.phrase("Refresh failed");
            notify(icon, title, language.phrase(error), true);
        }
    }

    /// Whether Windows takes notifications from the icon.
    pub(super) fn notifies(&self) -> bool {
        self.icon.is_some() && self.presence().show_icon
    }

    pub(super) fn notify(&self, title: &str, text: &str, warning: bool) {
        if let Some(icon) = self.icon.as_ref().filter(|_| self.notifies()) {
            notify(icon, title, text, warning);
        }
    }

    /// Why the refresh from the menu failed, once a scan answers it.
    fn settle<'a>(&mut self, refresh: u64, error: Option<&'a str>) -> Option<&'a str> {
        self.refreshing.take_if(|wanted| refresh >= *wanted)?;
        error
    }

    /// Returns whether the tray now needs other readings.
    pub(super) fn settings_ui(
        &mut self,
        ui: &mut Ui,
        chrome: &mut Chrome,
        quotas: &[Quota],
    ) -> bool {
        let wanted = self.wants();
        let mut presence = self.presence();
        let mut summary = String::from(phrase(ui, self.settings.label()));
        if presence.tray_only {
            summary = format!("{summary} · {}", phrase(ui, "Tray-only mode"));
        }
        hero(
            ui,
            "System Tray",
            "Keep live token usage or quotas visible in the system tray.",
            &summary,
            &mut presence.show_icon,
        );
        surface(ui, presence.show_icon, |ui| {
            card(ui, "Content", |ui| {
                let parts = self.preview.as_deref().unwrap_or(&self.parts);
                if self
                    .settings
                    .ui(ui, &self.rows, parts, quotas, self.preview.is_some())
                {
                    self.commands.sync_display(self.settings.saved);
                    self.invalidate();
                    ui.ctx().request_repaint();
                }
            });
            card(ui, "Window & taskbar", |ui| {
                window_settings(ui, &mut presence, chrome);
            });
        });
        if presence != self.presence() {
            self.set_presence(presence);
        }
        if let Some(message) = self.settings.presence_message {
            ui.label(phrase(ui, message));
        }
        wanted != self.wants()
    }

    pub(super) fn apply_display(&mut self, layout: Layout) -> bool {
        let wanted = self.wants();
        if self.settings.apply_display(layout) {
            self.invalidate();
        }
        self.commands.sync_display(self.settings.saved);
        wanted != self.wants()
    }

    pub(super) fn restore_display_check(&self) {
        self.commands.sync_display(self.settings.saved);
    }

    pub(super) fn sync_window_mode(&self, mode: WindowMode) {
        let window = !self.presence().tray_only;
        self.commands.sync_window_mode(window.then_some(mode));
    }

    pub(super) fn sync_dock(&self, dock: &edge_dock::Dock) {
        self.commands.sync_dock(dock);
    }

    /// The Codex quota, the Claude quota and the live rate, when it shows them.
    pub(super) fn wants(&self) -> [bool; 3] {
        self.settings.wants()
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Writes the text typed since the last save.
    pub(super) fn flush(&mut self) {
        if self.settings.typing.take() {
            self.settings.save(self.settings.saved);
        }
    }

    /// Offers the accounts of a CLI in the menu.
    pub(super) fn sync_accounts(&mut self, cli: Cli, shown: AccountMenu, language: Language) {
        self.commands.sync_accounts(cli, shown, language);
    }

    /// The account at this place of the menu, unless the CLI uses it already.
    pub(super) fn account_slot(&self, cli: Cli, place: usize) -> Option<u64> {
        let group = &self.commands.accounts[cli as usize];
        let account = group.shown.accounts.get(place)?;
        account.0.filter(|_| !account.2)
    }

    /// Offers the recap of this year, if any, in the menu.
    pub(super) fn sync_recap(&mut self, year: Option<i32>) {
        if self.commands.sync_recap(year) {
            // The next update renames the entries.
            self.last_style = None;
        }
    }

    pub(super) fn update<'a>(
        &mut self,
        ctx: &Context,
        currency: currency::Display,
        due: bool,
        preview: bool,
        facts: impl FnOnce() -> Facts<'a>,
    ) -> bool {
        if self.settings.typing.due(ctx) {
            self.settings.save(self.settings.saved);
        }
        let now = Instant::now();
        // A hidden icon follows the other updates without asking for its own.
        let shown = self.presence().show_icon;
        let wake = |at: Instant| {
            if shown {
                ctx.request_repaint_after(at.saturating_duration_since(now));
            }
        };
        if self.tooltip_retry.is_some_and(|retry| now >= retry) {
            self.update_tooltip();
        }
        let layout = self.settings.saved;
        let language = language_of(ctx);
        let style = Style {
            language,
            refreshing: self.refreshing.is_some(),
            currency,
            show_used: limit_settings::show_used(ctx),
            preview,
            drawing: self.drawing(ctx, due),
        };
        if !self.dirty
            && self.last_style == Some(style)
            && self.expiry.is_none_or(|expiry| now < expiry)
            && self.image.retry.is_none_or(|retry| now < retry)
        {
            if let Some(expiry) = self.expiry {
                wake(expiry);
            }
            return false;
        }
        let texts = |style: Style| (style.language, style.refreshing);
        if self.last_style.map(texts) != Some(texts(style)) {
            self.commands.translate(language, style.refreshing);
        }
        let facts = facts();
        self.preview = None;
        let reader = Reader {
            facts: &facts,
            currency,
            show_used: style.show_used,
            now: Utc::now(),
        };
        let usage_mark = layout.shows_usage().then(|| {
            let by_cost = layout.cost && !layout.tokens;
            reader.usage_mark(layout.period, by_cost)
        });
        let resolved = layout.drawn.map(|drawn| {
            let items = self.settings.items();
            let live = reader.resolve(drawn, &items, false);
            if preview && shown {
                self.preview = reader.quota_preview(drawn, &items, &live.parts);
            }
            live
        });
        let quota = limit_readings::find(facts.quotas, Provider::CODEX).filter(|_| layout.quota);
        let left = quota.and_then(|quota| (quota.until - Utc::now()).to_std().ok());
        self.expiry = left.map(|left| now + left);
        self.dirty = false;
        self.last_style = Some(style);
        let usage = facts.usage.for_period(layout.period);
        #[cfg(target_os = "macos")]
        {
            let title = layout.title(facts.compact, &usage, currency);
            if let Some(icon) = self.icon.as_ref().filter(|_| self.title != title) {
                icon.set_title((!title.is_empty()).then_some(&title));
                self.title = title;
            }
        }
        let mut rows = layout.readouts(language, usage, currency, quota, style.show_used);
        let (parts, next) = resolved.map_or(
            (usage_mark.flatten().into_iter().collect(), None),
            |resolved| {
                rows.extend(resolved.rows);
                (resolved.parts, resolved.next)
            },
        );
        self.expiry = [self.expiry, next].into_iter().flatten().min();
        self.parts = parts;
        if shown
            && let Some(icon) = self.image.next(&self.parts, style.drawing)
            && let Some(shown) = &self.icon
            && shown.set_icon(Some(icon)).is_err()
        {
            // The taskbar may be restarting.
            self.image.retry = Some(now + Duration::from_secs(5));
        }
        if let Some(expiry) = self.expiry {
            wake(expiry);
        }
        let shows_usage = layout.shows_usage()
            || layout
                .drawn
                .is_some_and(|drawn| drawn.shows_usage(&self.settings.items()));
        let scope = facts.all_devices_scope(language, Some(layout.period));
        if let Some(scope) = scope.filter(|_| shows_usage) {
            rows.insert(0, scope.to_owned());
        }
        self.set_readouts(rows)
    }

    /// The frames of an animation use the last colours.
    fn drawing(&mut self, ctx: &Context, due: bool) -> (Look, i32) {
        let palette = Palette::active(ctx);
        let (look, size) = match self.drawing {
            Some((last, drawing)) if last == palette && !due => drawing,
            _ => {
                let drawing = taskbar(palette);
                self.drawing = Some((palette, drawing));
                drawing
            }
        };
        let badge = self.settings.saved.badge;
        (Look { badge, ..look }, size)
    }

    fn set_readouts(&mut self, rows: Vec<String>) -> bool {
        if self.rows == rows {
            return false;
        }
        if self.rows.len() != rows.len() {
            let readouts: Vec<_> = rows
                .iter()
                .map(|row| MenuItem::new(row, false, None))
                .collect();
            // macOS makes menus only on the main thread, where no test runs.
            if cfg!(not(all(test, target_os = "macos"))) {
                let Ok(menu) = self.commands.menu(&readouts) else {
                    return false;
                };
                if let Some(icon) = &self.icon {
                    icon.set_menu(Some(Box::new(menu)));
                }
            }
            self.readouts = readouts;
        } else {
            for ((item, previous), next) in self.readouts.iter().zip(&self.rows).zip(&rows) {
                if previous != next {
                    item.set_text(next);
                }
            }
        }
        self.rows = rows;
        self.update_tooltip();
        true
    }

    /// Fails while Windows shows no taskbar, for example when Explorer restarts. The next
    /// frame that is drawn anyway tries again.
    fn update_tooltip(&mut self) {
        let icon = self.icon.as_ref().filter(|_| self.presence().show_icon);
        let shown = |icon: &TrayIcon| icon.set_tooltip(Some(tooltip(&self.rows))).is_ok();
        let failed = !icon.is_none_or(shown);
        self.tooltip_retry = failed.then(|| Instant::now() + Duration::from_secs(5));
    }
}

fn window_settings(ui: &mut Ui, presence: &mut Presence, chrome: &mut Chrome) {
    *presence = presence.normalized();
    ui.add_enabled_ui(presence.show_icon, |ui| {
        switch_row(ui, "Tray-only mode", &mut presence.tray_only);
    });
    if presence.tray_only {
        note(
            ui,
            "Hide the main window; show a popover from the system tray.",
        );
    } else if presence.show_icon {
        chrome.taskbar_settings(ui);
    } else {
        chrome.taskbar_error_ui(ui);
    }
}

fn tooltip(rows: &[String]) -> String {
    let mut text = String::from(TITLE);
    let mut length = text.len();
    for row in rows {
        let row_length = row.encode_utf16().count() + 1;
        if length + row_length > TOOLTIP_LENGTH {
            break;
        }
        text.push('\n');
        text.push_str(row);
        length += row_length;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{ModelReport, ModelUsage, Tokens};
    use std::collections::BTreeMap;

    #[test]
    fn review_a_tray_today_includes_the_paired_device() {
        use crate::windows::all_devices::tests::{laptop, of};
        use crate::windows::surface_facts::tests::with_facts;

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut locales = crate::desktop_locale::Settings::open(root.path(), &ctx, false);
        assert!(locales.choose(Language::English, &ctx));
        let (sender, _) = std::sync::mpsc::channel();
        let mut tray = Surface::new(&ctx, &sender, root.path(), false).unwrap();
        tray.settings.saved = Layout::combined(Period::Today, true, false);
        let display = currency::Settings::open(root.path()).display();
        with_facts(None, |facts| {
            let day = facts.usage.today;
            let devices = of(&serde_json::json!([laptop(day)]), day);
            tray.update(&ctx, display, false, false, || Facts {
                usage: facts.usage.with(&devices),
                ..*facts
            });
        });
        assert!(tray.rows.iter().any(|row| row == "Today · 450 tokens"));
    }

    #[test]
    fn review_a_tray_marks_usage_from_all_devices_in_the_menu_and_tooltip() {
        use crate::windows::all_devices::tests::{laptop, of};
        use crate::windows::surface_facts::tests::with_facts;

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut locales = crate::desktop_locale::Settings::open(root.path(), &ctx, false);
        assert!(locales.choose(Language::English, &ctx));
        let (sender, _) = std::sync::mpsc::channel();
        let mut tray = Surface::new(&ctx, &sender, root.path(), false).unwrap();
        tray.settings.saved = Layout::combined(Period::Today, true, false);
        let display = currency::Settings::open(root.path()).display();
        with_facts(None, |facts| {
            tray.update(&ctx, display, false, false, || *facts);
            assert!(!tooltip(&tray.rows).contains("All devices"));
            tray.invalidate();
            let day = facts.usage.today;
            let devices = of(&serde_json::json!([laptop(day)]), day);
            tray.update(&ctx, display, false, false, || Facts {
                usage: facts.usage.with(&devices),
                ..*facts
            });
        });
        assert!(tray.rows.iter().any(|row| row.contains("All devices")));
        assert!(tooltip(&tray.rows).contains("All devices"));
    }

    #[cfg(windows)]
    #[test]
    fn replacing_readout_rows_keeps_the_native_views_and_routes() {
        use tray_icon::menu::{ContextMenu, MenuItemKind};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMenuItemCount, GetMenuItemID, GetSubMenu, HMENU,
        };

        let view_ids = |menu: &Menu, expected_count| {
            let root = menu.hpopupmenu() as HMENU;
            let submenu = unsafe { GetSubMenu(root, 1) };
            assert_eq!(unsafe { GetMenuItemCount(root) }, expected_count);
            assert!(!submenu.is_null());
            assert_eq!(unsafe { GetMenuItemCount(submenu) }, 7);
            (0..7)
                .map(|index| unsafe { GetMenuItemID(submenu, index) })
                .collect::<Vec<_>>()
        };
        let (mut commands, callbacks) = MenuCommands::new().unwrap();
        let initial = commands.menu(&[]).unwrap();
        let original_ids = view_ids(&initial, 12);
        assert!(original_ids.iter().all(|id| *id != 0 && *id != u32::MAX));
        assert_eq!(
            original_ids
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            7
        );
        let rows = (1..=5)
            .map(|index| MenuItem::new(format!("Readout {index}"), false, None))
            .collect::<Vec<_>>();
        let expanded = commands.menu(&rows).unwrap();
        drop(initial);
        assert_eq!(view_ids(&expanded, 18), original_ids);
        let collapsed = commands.menu(&[]).unwrap();
        drop(expanded);
        assert_eq!(view_ids(&collapsed, 12), original_ids);

        assert!(commands.sync_recap(Some(2025)));
        assert!(commands.sync_recap(Some(2026)));
        assert!(!commands.sync_recap(Some(2026)));
        commands.translate(Language::English, false);
        let items = collapsed.items();
        let item = &items[RECAP];
        let text = item.as_menuitem().unwrap().text();
        assert_eq!(text, "2026 Recap");
        let (_, action) = callbacks.iter().find(|(id, _)| id == item.id()).unwrap();
        assert!(matches!(action.action(), Action::Recap));
        assert!(commands.sync_recap(None));
        assert_eq!(collapsed.items().len(), 12);
        let version = collapsed.items()[8].as_menuitem().unwrap().text();
        assert_eq!(version, format!("Version {}", env!("CARGO_PKG_VERSION")));

        let mut names = Vec::new();
        for item in commands.views.0.as_ref().unwrap().items() {
            let MenuItemKind::MenuItem(item) = item else {
                panic!("Expected a working tray command");
            };
            let (_, action) = callbacks.iter().find(|(id, _)| id == item.id()).unwrap();
            let name = item.text();
            assert!(
                matches!(
                    (name.as_str(), action.action()),
                    ("Home", Action::Show)
                        | ("Projects", Action::Projects(ProjectRange::Today))
                        | ("Sessions", Action::Sessions)
                        | ("Limits", Action::Limits)
                        | ("Devices", Action::Devices)
                        | ("Trends", Action::Trends)
                        | ("Status", Action::ProviderStatus)
                ),
                "Incorrect route for {name}"
            );
            names.push(name);
        }
        assert_eq!(
            names,
            [
                "Home", "Projects", "Sessions", "Limits", "Devices", "Trends", "Status"
            ]
        );
    }

    /// The texts of a native menu from top to bottom, with their IDs and checks.
    #[cfg(windows)]
    fn entries(
        menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    ) -> Vec<(String, u32, bool)> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMenuItemCount, GetMenuItemID, GetMenuState, GetMenuStringW, GetSubMenu,
            MF_BYPOSITION, MF_CHECKED,
        };
        let mut found = Vec::new();
        for index in 0..unsafe { GetMenuItemCount(menu) } {
            let mut text = [0; 128];
            let at = index as u32;
            let length = unsafe { GetMenuStringW(menu, at, text.as_mut_ptr(), 128, MF_BYPOSITION) };
            let sub = unsafe { GetSubMenu(menu, index) };
            let checked =
                sub.is_null() && unsafe { GetMenuState(menu, at, MF_BYPOSITION) } & MF_CHECKED != 0;
            let id = unsafe { GetMenuItemID(menu, index) };
            found.push((
                String::from_utf16_lossy(&text[..length as usize]),
                id,
                checked,
            ));
            if !sub.is_null() {
                found.extend(entries(sub));
            }
        }
        found
    }

    #[cfg(windows)]
    #[test]
    fn the_menu_offers_the_accounts_of_codex_once_there_are_two() {
        let (mut commands, callbacks) = MenuCommands::new().unwrap();
        let root = commands.menu(&[]).unwrap();
        let shown = |names: &[&str], current: usize| AccountMenu {
            accounts: names
                .iter()
                .enumerate()
                .map(|(place, name)| (Some(place as u64), name.to_string(), place == current))
                .collect(),
            switching: false,
        };
        let english = Language::English;
        commands.sync_accounts(Cli::Codex, shown(&["Home"], 0), english);
        assert_eq!(root.items().len(), 12);
        commands.sync_accounts(Cli::Codex, shown(&["Home", "R&D", "Study"], 1), english);
        let menu = root.items()[RECAP].as_submenu().unwrap().clone();
        assert_eq!((root.items().len(), menu.items().len()), (13, 3));
        assert_eq!(menu.text(), "Codex · R&&D");
        let checks = |menu: &Submenu| -> Vec<_> {
            let items = menu.items().into_iter();
            let checks = items.map(|item| item.as_check_menuitem().unwrap().clone());
            checks
                .map(|item| (item.text(), item.is_checked()))
                .collect()
        };
        assert_eq!(checks(&menu)[1], ("R&&D".into(), true));
        // The choice of the third one names its place.
        let third = menu.items()[2].id().clone();
        let (_, action) = callbacks.iter().find(|(id, _)| *id == third).unwrap();
        assert!(matches!(
            action.action(),
            Action::TrayAccount(Cli::Codex, 2)
        ));
        // The system checks what was clicked, but the account changes only with the switch.
        commands.accounts[0].items[2].set_checked(true);
        commands.sync_accounts(Cli::Codex, shown(&["Home", "R&D", "Study"], 1), english);
        assert!(!checks(&menu)[2].1);
        // Those of the other CLI come after them, whichever was there first.
        commands.sync_accounts(Cli::Antigravity, shown(&["One", "Two"], 5), english);
        let other = root.items()[RECAP + 1].as_submenu().unwrap().clone();
        assert_eq!(other.text(), "Antigravity CLI Account");
        commands.sync_accounts(Cli::Codex, shown(&["Home"], 0), english);
        assert_eq!(root.items()[RECAP].id(), other.id());
        commands.sync_accounts(Cli::Codex, shown(&["Home", "R&D", "Study"], 1), english);
        assert_eq!(root.items()[RECAP].id(), menu.id());
        commands.sync_accounts(Cli::Antigravity, AccountMenu::default(), english);
        assert_eq!(root.items().len(), 13);
        commands.sync_recap(Some(2026));
        assert_eq!(root.items()[RECAP + 1].id(), menu.id());
        // The menu of the next rows has it too, and it goes with the accounts.
        drop(root);
        let root = commands.menu(&[]).unwrap();
        assert_eq!(root.items()[RECAP + 1].id(), menu.id());
        commands.sync_accounts(Cli::Codex, shown(&["Home"], 0), english);
        assert_eq!((root.items().len(), menu.items().len()), (13, 1));
    }

    #[cfg(windows)]
    #[test]
    fn a_refresh_from_the_menu_shows_there_and_only_its_failure_is_reported() {
        use tray_icon::menu::ContextMenu;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMenuState, MF_BYPOSITION, MF_DISABLED,
        };

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let (sender, _) = std::sync::mpsc::channel();
        let mut tray = Surface::new(&ctx, &sender, root.path(), false).unwrap();
        let mut language = crate::desktop_locale::Settings::open(root.path(), &ctx, false);
        let display = currency::Settings::open(root.path()).display();
        let menu = tray.commands.menu(&[]).unwrap();
        let mut entry = |tray: &mut Surface, choice| {
            assert!(language.choose(choice, &ctx));
            crate::windows::surface_facts::tests::with_facts(None, |facts| {
                tray.update(&ctx, display, false, false, || Facts {
                    compact: crate::windows::detail_tokens::compact(&ctx),
                    ..*facts
                });
            });
            let state = unsafe { GetMenuState(menu.hpopupmenu() as _, 0, MF_BYPOSITION) };
            let (name, ..) = entries(menu.hpopupmenu() as _).swap_remove(0);
            (name, state & MF_DISABLED == 0)
        };
        let ready = ("Refresh Now".to_owned(), true);
        assert_eq!(entry(&mut tray, Language::English), ready);
        // A refresh that nobody asked for in the menu.
        assert_eq!(tray.settle(3, Some("Offline")), None);

        tray.refreshing = Some(4);
        let running = ("Refreshing…".to_owned(), false);
        assert_eq!(entry(&mut tray, Language::English), running);
        let running = ("更新中…".to_owned(), false);
        assert_eq!(entry(&mut tray, Language::Japanese), running);
        // An earlier scan doesn't answer it.
        assert_eq!(tray.settle(3, Some("Offline")), None);
        assert_eq!(entry(&mut tray, Language::Japanese), running);
        assert_eq!(tray.settle(4, Some("Offline")), Some("Offline"));
        assert_eq!(entry(&mut tray, Language::English), ready);
        assert_eq!(tray.settle(4, Some("Offline")), None);

        tray.refreshing = Some(5);
        assert_eq!(tray.settle(6, None), None);
        assert_eq!(tray.settle(6, Some("Offline")), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_menu_follows_the_language_and_keeps_its_commands_and_checks() {
        use tray_icon::menu::ContextMenu;

        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let (sender, _) = std::sync::mpsc::channel();
        let mut tray = Surface::new(&ctx, &sender, root.path(), false).unwrap();
        tray.commands.sync_window_mode(Some(WindowMode::Normal));
        tray.sync_recap(Some(2026));
        let mut language = crate::desktop_locale::Settings::open(root.path(), &ctx, false);
        let display = currency::Settings::open(root.path()).display();
        // The menu stays the same one, as it does while it is open.
        let menu = tray.commands.menu(&[]).unwrap();
        let mut update = |choice, due| {
            assert!(language.choose(choice, &ctx));
            crate::windows::surface_facts::tests::with_facts(None, |facts| {
                tray.update(&ctx, display, due, false, || Facts {
                    compact: crate::windows::detail_tokens::compact(&ctx),
                    ..*facts
                });
            });
            (entries(menu.hpopupmenu() as _), tray.rows.clone())
        };
        let (english, rows) = update(Language::English, true);
        assert_eq!(rows, ["Today · 400 tokens · Cost unavailable"]);
        let expect = [
            ("Refresh Now", "今すぐ更新"),
            ("Home", "ホーム"),
            ("2026 Recap", "2026年の振り返り"),
            ("Today Tokens + Cost", "今日のトークン + コスト"),
            ("Normal Window", "通常ウィンドウ"),
            ("Edge Dock", "エッジドック"),
            ("Quit Token Monitor", "Token Monitorを終了"),
        ];
        let (japanese, rows) = update(Language::Japanese, false);
        assert_eq!(rows, ["今日 · 400 トークン · 費用を取得できません"]);
        for (from, to) in expect {
            let at = english.iter().position(|(text, ..)| text == from).unwrap();
            assert_eq!(japanese[at].0, to);
        }
        for (old, new) in english.iter().zip(&japanese) {
            assert_eq!((old.1, old.2), (new.1, new.2), "{}", old.0);
            assert_eq!(old.0.is_empty(), new.0.is_empty());
            assert!(
                old.0.is_empty() || old.0 != new.0,
                "{} is still English",
                old.0
            );
        }
        assert_eq!(japanese.iter().filter(|(.., checked)| *checked).count(), 2);
        let mut recaps = Vec::new();
        let at = english.iter().position(|(text, ..)| text == "2026 Recap");
        for choice in Language::CHOICES {
            let (texts, _) = update(choice, false);
            recaps.push(texts[at.unwrap()].0.clone());
            let cut = |(text, ..): &&(String, u32, bool)| text.contains(['&', '\t']);
            assert!(texts.iter().find(cut).is_none(), "{choice:?}");
        }
        let expect = [
            "2026 Recap",
            "2026 回顧",
            "2026 回顾",
            "2026년 회고",
            "2026年の振り返り",
            "Retrospectiva de 2026",
            "Recapitulación de 2026",
        ];
        // The first choice is the language of Windows.
        assert_eq!(recaps[1..], expect);
        assert_eq!(update(Language::English, false).0, english);
    }

    #[cfg(windows)]
    #[test]
    fn native_display_menu_routes_and_restores_the_saved_selection() {
        use tray_icon::menu::ContextMenu;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMenuItemCount, GetMenuItemID, GetMenuState, GetSubMenu, MF_BYPOSITION, MF_CHECKED,
        };

        let (commands, callbacks) = MenuCommands::new().unwrap();
        let native_items = |menu: &Menu| {
            let sub = unsafe { GetSubMenu(menu.hpopupmenu() as _, 4) };
            assert!(!sub.is_null());
            assert_eq!(unsafe { GetMenuItemCount(sub) }, 17);
            (0..17)
                .map(|index| {
                    let state = unsafe { GetMenuState(sub, index, MF_BYPOSITION) };
                    assert_ne!(state, u32::MAX);
                    let id = unsafe { GetMenuItemID(sub, index as i32) };
                    assert_ne!(id, u32::MAX);
                    (id, state & MF_CHECKED != 0)
                })
                .collect::<Vec<_>>()
        };

        commands.sync_display(Layout::default());
        let original = commands.menu(&[]).unwrap();
        let initial = native_items(&original);
        assert_eq!(initial.iter().position(|(_, checked)| *checked), Some(2));
        for (index, item) in commands.displays.iter().enumerate() {
            let (_, route) = callbacks.iter().find(|(id, _)| id == item.id()).unwrap();
            if let Some((label, layout)) = DISPLAY_PRESETS.get(index) {
                assert_eq!(item.text(), *label);
                assert!(matches!(route.action(), Action::TrayDisplay(saved) if saved == *layout));
            } else {
                assert_eq!(item.text(), "Custom");
                assert!(matches!(route.action(), Action::SettingsTray));
            }
        }
        let month = Layout::combined(Period::Month, false, true);
        commands.sync_display(month);
        commands.displays[4].set_checked(false);
        commands.sync_display(month);
        let rows = [MenuItem::new("Today · 140 tokens", false, None)];
        let rebuilt = commands.menu(&rows).unwrap();
        drop(original);
        let updated = native_items(&rebuilt);
        assert_eq!(
            initial.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            updated.iter().map(|(id, _)| id).collect::<Vec<_>>()
        );
        assert_eq!(
            updated
                .iter()
                .enumerate()
                .filter_map(|(index, (_, checked))| checked.then_some(index))
                .collect::<Vec<_>>(),
            [4]
        );
        commands.sync_display(Layout {
            quota: true,
            ..month
        });
        assert_eq!(
            native_items(&rebuilt)
                .iter()
                .position(|(_, checked)| *checked),
            Some(16)
        );
    }

    #[cfg(windows)]
    #[test]
    fn window_presentation_menu_keeps_native_ids_and_follows_the_saved_mode() {
        use tray_icon::menu::ContextMenu;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMenuItemCount, GetMenuItemID, GetMenuState, GetSubMenu, MF_BYPOSITION, MF_CHECKED,
        };

        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut chrome = Chrome::open(temp.path(), &ctx);
        let (commands, callbacks) = MenuCommands::new().unwrap();
        for (item, mode) in &commands.window_checks {
            let (_, action) = callbacks.iter().find(|(id, _)| id == item.id()).unwrap();
            assert!(matches!(action.action(), Action::TrayWindow(value) if value == *mode));
        }
        let state = |menu: &Menu| {
            let submenu = unsafe { GetSubMenu(menu.hpopupmenu() as _, 5) };
            assert!(!submenu.is_null());
            assert_eq!(unsafe { GetMenuItemCount(submenu) }, 4);
            [0, 1, 2, 3].map(|index| {
                let id = unsafe { GetMenuItemID(submenu, index) };
                let checked = unsafe { GetMenuState(submenu, index as u32, MF_BYPOSITION) };
                assert_ne!(id, u32::MAX);
                assert_ne!(checked, u32::MAX);
                (id, checked & MF_CHECKED != 0)
            })
        };

        commands.sync_window_mode(Some(chrome.window_mode()));
        let original = commands.menu(&[]).unwrap();
        let before = state(&original);
        assert_eq!(
            before.map(|(_, checked)| checked),
            [false, false, true, false]
        );
        assert!(chrome.set_window_mode(&ctx, WindowMode::Floating));
        assert!(chrome.set_window_mode(&ctx, WindowMode::Floating));

        let reopened = Chrome::open(temp.path(), &Context::default());
        commands.sync_window_mode(Some(reopened.window_mode()));
        let rebuilt = commands
            .menu(&[MenuItem::new("Today", false, None)])
            .unwrap();
        drop(original);
        let after = state(&rebuilt);
        assert_eq!(before.map(|(id, _)| id), after.map(|(id, _)| id));
        assert_eq!(
            after.map(|(_, checked)| checked),
            [false, true, false, false]
        );
        commands.sync_window_mode(None);
        assert_eq!(
            state(&rebuilt).map(|(_, checked)| checked),
            [true, false, false, false]
        );
    }

    #[cfg(windows)]
    #[test]
    fn dock_menu_commands_keep_native_ids_and_follow_the_saved_layout() {
        use edge_dock::{Shortcut, Visibility};
        use tray_icon::menu::ContextMenu;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetMenuItemCount, GetMenuItemID, GetMenuState, GetSubMenu, MF_BYPOSITION, MF_CHECKED,
        };

        let root = tempfile::tempdir().unwrap();
        let (sender, _) = std::sync::mpsc::channel();
        let mut dock = edge_dock::Dock::open(root.path(), sender.clone(), true);
        let (commands, callbacks) = MenuCommands::new().unwrap();
        let state = |menu: &Menu| {
            let submenu = unsafe { GetSubMenu(menu.hpopupmenu() as _, 6) };
            assert!(!submenu.is_null());
            assert_eq!(unsafe { GetMenuItemCount(submenu) }, 10);
            [0, 2, 3, 4, 6, 7].map(|index| {
                let id = unsafe { GetMenuItemID(submenu, index) };
                let state = unsafe { GetMenuState(submenu, index as u32, MF_BYPOSITION) };
                assert_ne!(id, u32::MAX);
                assert_ne!(state, u32::MAX);
                (id, state & MF_CHECKED != 0)
            })
        };
        commands.sync_dock(&dock);
        let menu = commands.menu(&[]).unwrap();
        let old = state(&menu);
        assert_eq!(
            old.map(|(_, checked)| checked),
            [false, true, false, false, false, true]
        );
        for (index, (item, _)) in commands.dock_checks.iter().enumerate() {
            let (_, action) = callbacks.iter().find(|(id, _)| id == item.id()).unwrap();
            let Action::TrayDock(shortcut) = action.action() else {
                panic!("Expected dock command")
            };
            assert!(matches!(
                (index, shortcut),
                (0, Shortcut::Toggle)
                    | (1, Shortcut::Mode(Visibility::AutoHide))
                    | (2, Shortcut::Mode(Visibility::Always))
                    | (3, Shortcut::Mode(Visibility::AlwaysExceptFullScreen))
                    | (4, Shortcut::Side(Edge::Left))
                    | (5, Shortcut::Side(Edge::Right))
                    | (6, Shortcut::Side(Edge::Top))
                    | (7, Shortcut::Side(Edge::Bottom))
            ));
        }
        assert_eq!(dock.apply_shortcut(Shortcut::Toggle), Ok(true));
        assert_eq!(
            dock.apply_shortcut(Shortcut::Mode(Visibility::Always)),
            Ok(false)
        );
        assert_eq!(dock.apply_shortcut(Shortcut::Side(Edge::Left)), Ok(false));
        let reopened = edge_dock::Dock::open(root.path(), sender, true);
        commands.sync_dock(&reopened);
        let updated = commands
            .menu(&[MenuItem::new("Readout", false, None)])
            .unwrap();
        drop(menu);
        let new = state(&updated);
        assert_eq!(old.map(|(id, _)| id), new.map(|(id, _)| id));
        assert_eq!(
            new.map(|(_, checked)| checked),
            [true, false, true, false, true, false]
        );
    }

    #[test]
    fn only_a_new_profile_starts_without_readouts_or_with_tokens_on_a_mac() {
        let root = tempfile::tempdir().unwrap();
        // An earlier version left the file out until the tray was changed.
        let earlier = Settings::open(root.path(), false);
        assert_eq!(earlier.saved, Layout::combined(Period::Today, true, true));
        assert!(!earlier.path.exists());

        let settings = Settings::open(root.path(), true);
        let mac = cfg!(target_os = "macos");
        let first = if mac { "Tokens Today" } else { "Icon only" };
        assert_eq!(settings.label(), first);
        assert_eq!(settings.message, None);
        // The next start keeps it, although the profile is no longer new.
        assert_eq!(Settings::open(root.path(), false).saved, Layout::NEW);

        // A choice that came with an imported profile stays.
        let month = Layout::combined(Period::Month, false, true);
        assert!(Settings::open(root.path(), false).save(month));
        assert_eq!(Settings::open(root.path(), true).saved, month);
    }

    #[test]
    fn the_badge_stays_with_every_display_and_is_no_change_to_one() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path(), false);
        let first = settings.saved.display_preset();
        assert!(settings.save(settings.saved.with_badge(true)));
        assert_eq!(settings.saved.display_preset(), first);
        assert!(settings.apply_display(Layout::drawing(Drawn::Limits)));
        let reopened = Settings::open(root.path(), false).saved;
        assert_eq!(reopened, Layout::drawing(Drawn::Limits).with_badge(true));
        let file = std::fs::read_to_string(root.path().join("tray-layout.json")).unwrap();
        assert!(file.contains("badge"));
        assert!(settings.save(reopened.with_badge(false)));
        let file = std::fs::read_to_string(root.path().join("tray-layout.json")).unwrap();
        assert!(!file.contains("badge"));
    }

    #[test]
    fn display_preset_reopens_and_replaces_a_custom_layout() {
        let root =
            std::env::temp_dir().join(format!("token-monitor-tray-{}", uuid::Uuid::new_v4()));
        let mut settings = Settings::open(&root, false);
        let month = Layout::combined(Period::Month, false, true);
        assert!(settings.apply_display(month));
        assert_eq!(settings.saved, month);
        assert_eq!(Settings::open(&root, false).saved, month);

        assert!(settings.save(Layout {
            quota: true,
            ..month
        }));
        assert_eq!(settings.label(), "Custom…");
        let icon = Layout::combined(Period::Today, false, false);
        assert!(settings.apply_display(icon));
        assert_eq!(settings.label(), "Icon only");
        assert!(!settings.apply_display(icon));
        assert_eq!(Settings::open(&root, false).saved, icon);
        assert_eq!(
            Layout {
                period: Period::Month,
                by_tool: true,
                ..icon
            }
            .display_preset(),
            icon.display_preset()
        );

        let path = settings.path.clone();
        settings.path = path.join("unwritable.json");
        assert!(!settings.apply_display(month));
        assert!(settings.message.is_some());
        assert_eq!(settings.saved, icon);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn the_icon_changes_only_with_its_content_and_releases_the_old_one() {
        use composition::tests::resolved;

        let palette = Palette::for_dark(true);
        let dark = Look::on_taskbar(palette, false);
        let parts = |show_used| resolved(Drawn::Limits, &[], show_used, false, None).parts;
        let (left, used) = (parts(false), parts(true));
        let mut image = Image::default();
        assert!(image.next(&[], (dark, 16)).is_some(), "The app icon");
        assert!(image.next(&[], (dark, 16)).is_none());
        assert!(image.next(&[], (dark, 20)).is_some(), "Another scale");
        assert!(image.next(&left, (dark, 16)).is_some());
        assert!(image.next(&parts(false), (dark, 16)).is_none());
        assert!(image.next(&used, (dark, 16)).is_some());
        assert!(image.next(&used, (dark, 20)).is_some());
        let light = Look::on_taskbar(palette, true);
        assert!(image.next(&used, (light, 20)).is_some());
        image.retry = Some(Instant::now());
        assert!(image.next(&used, (light, 20)).is_some());
        assert!(
            image.next(&[], (light, 20)).is_some(),
            "Back to the app icon"
        );
        assert!(image.next(&[], (light, 20)).is_none());

        #[cfg(windows)]
        let before = crate::windows::surface::tests::handles();
        let mut held = None;
        for index in 0..300 {
            let next = if index % 2 == 0 { &left } else { &used };
            held = image.next(next, (dark, 16));
            assert!(held.is_some());
        }
        #[cfg(windows)]
        let after = crate::windows::surface::tests::handles();
        // Each icon uses three objects. Other tests hold a few of their own.
        #[cfg(windows)]
        for (before, after) in before.into_iter().zip(after) {
            assert!(after < before + 100, "{before} to {after}");
        }
        drop(held);
        let (_, size) = taskbar(palette);
        assert!((16..=64).contains(&size));
    }

    #[test]
    fn the_frames_of_an_animation_use_the_last_taskbar_colours() {
        use crate::windows::surface_facts::tests::with_facts;

        let root = tempfile::tempdir().unwrap();
        let ctx = composition::tests::typing();
        let mut tray =
            Surface::new(&ctx, &std::sync::mpsc::channel().0, root.path(), false).unwrap();
        tray.settings.saved = Layout::drawing(Drawn::Limits);
        let currency = currency::Settings::open(root.path()).display();
        let update = |tray: &mut Surface, due| {
            with_facts(None, |facts| {
                tray.update(&ctx, currency, due, false, || Facts { ..*facts });
            });
            tray.drawing.unwrap().1.1
        };
        // Windows has no such size.
        assert_ne!(update(&mut tray, false), 7);
        tray.drawing.as_mut().unwrap().1.1 = 7;
        assert_eq!(update(&mut tray, false), 7);
        assert_ne!(update(&mut tray, true), 7);
    }

    #[test]
    fn drawn_displays_reopen_and_older_and_newer_files_still_load() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path(), false);
        for (index, (_, layout)) in DISPLAY_PRESETS.iter().enumerate().rev() {
            assert_eq!(layout.display_preset(), Some(index));
            settings.apply_display(*layout);
            assert_eq!(settings.label(), DISPLAY_LABELS[index]);
            assert_eq!(Settings::open(root.path(), false).saved, *layout);
        }
        let read = |raw: &str| {
            std::fs::write(root.path().join("tray-layout.json"), raw).unwrap();
            let settings = Settings::open(root.path(), false);
            assert!(!settings.unreadable, "{raw}");
            settings.saved
        };
        let old = r#"{"period":"month","tokens":true,"cost":false,"byTool":true,"quota":true}"#;
        let layout = read(old);
        assert_eq!(layout.drawn, None);
        assert_eq!(serde_json::to_string(&layout).unwrap(), old);
        let newer = read(
            r#"{"period":"today","drawn":"custom","items":[{"style":"hologram"},{"style":"dot"}]}"#,
        );
        assert_eq!(newer.display_preset(), None);
        assert_eq!(Settings::open(root.path(), false).items().len(), 1);
        let newer = read(r#"{"period":"month","tokens":true,"cost":false,"drawn":"hologram"}"#);
        assert_eq!(newer, Layout::combined(Period::Month, true, false));
        for period in ["yesterday", "fortnight"] {
            let newer = read(&format!(
                r#"{{"period":"{period}","tokens":true,"cost":false}}"#
            ));
            assert_eq!(newer, Layout::combined(Period::Today, true, false));
        }
    }

    #[test]
    fn a_custom_icon_keeps_its_items_and_older_custom_rows_keep_the_app_icon() {
        use crate::desktop_look::rows::drawn;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tray-layout.json");
        let old = r#"{"period":"today","tokens":true,"cost":false,"byTool":true,"quota":false}"#;
        std::fs::write(&path, old).unwrap();
        let mut settings = Settings::open(root.path(), false);
        assert_eq!(settings.label(), "Custom…");
        assert_eq!(settings.items(), composition::first_items());
        let labels = drawn(|ui| assert!(!settings.ui(ui, &[], &[], &[], false)));
        for label in ["Token Monitor icon", "Add display item", "Usage range"] {
            assert!(labels.contains_key(label), "{label}");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);

        let items = composition::tests::every_style()[..12].to_vec();
        let custom = Layout {
            drawn: Some(Drawn::Custom),
            ..Layout::combined(Period::Today, true, false)
        };
        assert!(settings.save_with(custom, Some(items.clone())));
        let mut reopened = Settings::open(root.path(), false);
        assert_eq!((reopened.saved, reopened.items()), (custom, items.clone()));
        assert_eq!(reopened.label(), "Custom…");
        assert_eq!(reopened.wants(), [true; 3]);
        assert!(reopened.save_presence(Presence {
            show_icon: false,
            tray_only: false,
        }));
        assert_eq!(reopened.wants(), [false; 3], "A hidden icon reads nothing");
        // Another choice keeps the items for the next time.
        assert!(reopened.apply_display(Layout::default()));
        assert_eq!(Settings::open(root.path(), false).items(), items);
    }

    #[test]
    fn items_from_a_newer_version_are_kept_beside_the_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("tray-layout.json");
        let newer = r#"{"period":"today","tokens":true,"cost":false,"byTool":false,"quota":false,"drawn":"custom","items":[{"style":"hologram"}]}"#;
        std::fs::write(&path, newer).unwrap();
        let mut settings = Settings::open(root.path(), false);
        assert!(settings.apply_display(Layout::default()));
        assert!(settings.message.unwrap().contains("newer version"));
        let kept = root.path().join("tray-layout.newer-1.json");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), newer);
    }

    #[test]
    fn tray_only_mode_reopens_and_ends_when_the_icon_is_hidden() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = Settings::open(root.path(), false);
        assert_eq!(settings.presence, Presence::default());
        let tray_only = Presence {
            show_icon: true,
            tray_only: true,
        };
        assert!(settings.save_presence(tray_only));
        assert_eq!(Settings::open(root.path(), false).presence, tray_only);

        let hidden = Presence {
            show_icon: false,
            tray_only: false,
        };
        assert!(settings.save_presence(Presence {
            show_icon: false,
            ..tray_only
        }));
        assert_eq!(settings.presence, hidden);
        assert_eq!(Settings::open(root.path(), false).presence, hidden);

        std::fs::write(
            &settings.presence_path,
            r#"{"showIcon":false,"trayOnly":true}"#,
        )
        .unwrap();
        assert_eq!(Settings::open(root.path(), false).presence, hidden);
        settings.presence_path = root.path().to_owned();
        assert!(!settings.save_presence(tray_only));
        assert_eq!(settings.presence, hidden);
        assert!(settings.presence_message.is_some());
    }

    #[test]
    fn choosing_the_default_replaces_unreadable_tray_settings() {
        let root = tempfile::tempdir().unwrap();
        for name in ["tray-layout.json", "tray-presence.json"] {
            std::fs::write(root.path().join(name), "{damaged").unwrap();
        }
        let mut settings = Settings::open(root.path(), false);
        assert!(settings.message.is_some() && settings.presence_message.is_some());
        assert!(!settings.apply_display(Layout::default()));
        assert!(settings.save_presence(Presence::default()));
        for message in [settings.message, settings.presence_message] {
            assert!(message.unwrap().contains("was kept"));
        }
        let reopened = Settings::open(root.path(), false);
        assert_eq!((reopened.message, reopened.presence_message), (None, None));
        for name in ["tray-layout", "tray-presence"] {
            let kept = root.path().join(format!("{name}.unreadable-1.json"));
            assert_eq!(std::fs::read(kept).unwrap(), b"{damaged");
        }
    }

    #[test]
    fn the_menu_bar_has_the_usage_beside_the_icon() {
        use crate::windows::surface_facts::tests::with_facts;

        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        with_facts(None, |facts| {
            let usage = facts.usage.for_period(Period::Today);
            let title = |layout: Layout| layout.title(facts.compact, &usage, currency);
            let count = facts.compact.tray_count(usage.tokens().unwrap());
            assert_eq!(title(Layout::combined(Period::Today, true, false)), count);
            let both = title(Layout::combined(Period::Today, true, true));
            assert!(both.starts_with(&format!("{count} · ")), "{both}");
            assert_eq!(title(Layout::ICON), "");
        });
    }

    #[test]
    fn window_settings_follow_the_tray_icon() {
        use crate::desktop_look::rows::drawn;

        let root = tempfile::tempdir().unwrap();
        let mut chrome = Chrome::open(root.path(), &Context::default());
        let mut panel = |show_icon, tray_only| {
            let mut presence = Presence {
                show_icon,
                tray_only,
            };
            let labels = drawn(|ui| window_settings(ui, &mut presence, &mut chrome));
            (
                labels["Tray-only mode"],
                labels.contains_key("Hide taskbar icon"),
            )
        };
        // Not every system can hide it.
        assert_eq!(panel(true, false), (true, cfg!(not(target_os = "linux"))));
        assert_eq!(panel(true, true), (true, false));
        assert_eq!(panel(false, true), (false, false));
    }

    #[test]
    fn readout_distinguishes_unavailable_and_zero_and_marks_partial_cost() {
        let layout = Layout::default();
        let settings = currency::Settings::open(Path::new("nonexistent-benchmark-profile"));
        let display = settings.display();
        let localized = |language, totals, pricing| {
            layout.readouts(
                language,
                RangeUsage {
                    totals,
                    pricing,
                    shared: None,
                },
                display,
                None,
                false,
            )
        };
        let rows = |totals, pricing| localized(Language::English, totals, pricing);
        assert_eq!(
            rows(None, None),
            ["Today · Usage unavailable · Cost unavailable"]
        );
        let report = ModelReport {
            unsorted: Default::default(),
            day: Utc::now().date_naive(),
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
            timing: None,
        };
        assert_eq!(
            rows(Some([0; Tool::ALL.len()]), Some(&report)),
            ["Today · 0 tokens · $0.00"]
        );
        let priced = ModelReport {
            unsorted: Default::default(),
            tools: BTreeMap::from([(
                Tool::Codex,
                ModelUsage {
                    tokens: Tokens {
                        input: 100,
                        ..Default::default()
                    },
                    cost_usd: 0.05,
                    unpriced_tokens: 50,
                },
            )]),
            day: report.day,
            models: BTreeMap::new(),
            timing: None,
        };
        let totals = crate::usage::core_counts(100, 0);
        assert_eq!(
            rows(Some(totals), Some(&priced)),
            ["Today · 100 tokens · $0.05 + 50 unpriced tokens"]
        );
        assert_eq!(
            localized(Language::Korean, Some(totals), Some(&priced)),
            ["오늘 · 100 토큰 · $0.05 + 가격 미정 토큰 50개"]
        );
    }

    #[test]
    fn tooltip_fits_complete_rows_in_windows_utf16_buffer() {
        let first = "🟢".repeat(50);
        let second = "1234567890".repeat(3);
        assert_eq!(
            tooltip(&[first.clone(), second]),
            format!("{TITLE}\n{first}")
        );
        assert_eq!(tooltip(&[]), TITLE);
    }
}

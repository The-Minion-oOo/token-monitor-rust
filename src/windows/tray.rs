use super::{
    Action, Period, ProjectRange, RangeUsage, TITLE, UsageView, appearance::muted, currency,
    dispatch, format_tokens, icon_pixels, profile_json,
};
use crate::tray_quota::{Observation, Window};
use crate::usage::Tool;
use chrono::Utc;
use eframe::egui::{self, Context, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc::Sender};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const TOOLTIP_LENGTH: usize = 127;
const PERIODS: [Period; 3] = [Period::Today, Period::Month, Period::AllTime];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Layout {
    pub(super) period: Period,
    tokens: bool,
    cost: bool,
    by_tool: bool,
    pub(super) quota: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            period: Period::Today,
            tokens: true,
            cost: true,
            by_tool: false,
            quota: false,
        }
    }
}

impl Layout {
    pub(super) fn shows_usage(self) -> bool {
        self.tokens || self.cost
    }

    pub(super) fn readouts(
        self,
        usage: RangeUsage<'_>,
        currency: currency::Display,
        quota: impl Iterator<Item = Window>,
    ) -> Vec<String> {
        let mut rows = Vec::new();
        if self.shows_usage() {
            let period = self.period.label();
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
                        format!("{period} · {}", tool.name()),
                        usage.totals.map(|_| tokens),
                        price,
                        currency,
                    ));
                }
            } else {
                rows.push(self.usage_row(
                    period.into(),
                    usage.totals.map(|totals| totals.into_iter().sum()),
                    usage.pricing.map(|report| report.pricing_totals()),
                    currency,
                ));
            }
        }
        if self.quota {
            let mut row = String::from("Codex quota (local)");
            for window in quota {
                let _ = write!(row, " · {}", window.remaining_label());
            }
            if row == "Codex quota (local)" {
                row.push_str(" · Unavailable");
            }
            rows.push(row);
        }
        rows
    }

    fn usage_row(
        self,
        mut label: String,
        tokens: Option<u128>,
        price: Option<(f64, u128)>,
        currency: currency::Display,
    ) -> String {
        if self.tokens {
            match tokens {
                Some(count) => {
                    let _ = write!(label, " · {} tokens", format_tokens(count));
                }
                None => label.push_str(" · Usage unavailable"),
            }
        }
        if self.cost {
            if let (Some(tokens), Some((usd, unpriced))) = (tokens, price) {
                let formatted = currency.cost(usd, tokens, unpriced);
                let _ = write!(label, " · {formatted}");
                if unpriced != 0 && unpriced < tokens {
                    label.push_str(" (partial)");
                }
            } else {
                label.push_str(" · Cost unavailable");
            }
        }
        label
    }
}

pub(super) struct Settings {
    path: PathBuf,
    pub(super) saved: Layout,
    draft: Layout,
    message: Option<&'static str>,
}

impl Settings {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("tray-layout.json");
        let (saved, message) = match profile_json::read::<Layout>(&path) {
            Ok(layout) if PERIODS.contains(&layout.period) => (layout, None),
            _ => (Layout::default(), Some("Could not read saved tray layout.")),
        };
        Self {
            path,
            saved,
            draft: saved,
            message,
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, rows: &[String]) -> bool {
        ui.heading("Tray readouts");
        ui.horizontal_wrapped(|ui| {
            ui.label("Usage range");
            egui::ComboBox::from_id_salt("tray-range")
                .selected_text(self.draft.period.label())
                .show_ui(ui, |ui| {
                    for period in PERIODS {
                        ui.selectable_value(&mut self.draft.period, period, period.label());
                    }
                });
        });
        ui.checkbox(&mut self.draft.tokens, "Show tokens");
        ui.checkbox(&mut self.draft.cost, "Show estimated cost");
        ui.add_enabled_ui(self.draft.shows_usage(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Usage layout");
                ui.selectable_value(&mut self.draft.by_tool, false, "Combined");
                ui.selectable_value(&mut self.draft.by_tool, true, "By tool");
            });
        });
        ui.checkbox(
            &mut self.draft.quota,
            "Show Codex quota from local sessions",
        );
        if self.draft.quota {
            ui.small("Shows recent limits recorded by Codex. Values expire after 15 minutes or when the limit window resets.");
        }
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.draft != self.saved || self.message.is_some(),
                    egui::Button::new("Save tray layout"),
                )
                .clicked()
            {
                if profile_json::write(&self.path, &self.draft).is_ok() {
                    self.saved = self.draft;
                    self.message = None;
                    changed = true;
                } else {
                    self.message = Some("Could not save the tray layout.");
                }
            }
            if ui.button("Reset to default").clicked() {
                self.draft = Layout::default();
            }
        });
        if let Some(message) = self.message {
            ui.label(message);
        }
        ui.separator();
        ui.label(RichText::new("Current tray menu").color(muted(ui)));
        ui.small("Hover for a quick view. Right-click the tray icon for every row.");
        if rows.is_empty() {
            ui.label("Icon only");
        }
        for row in rows {
            ui.label(row);
        }
        changed
    }
}

struct MenuCommands {
    refresh: MenuItem,
    views: Submenu,
    settings: MenuItem,
    quit: MenuItem,
}

type MenuAction = (MenuId, fn() -> Action);

impl MenuCommands {
    fn new() -> tray_icon::menu::Result<(Self, Vec<MenuAction>)> {
        let mut callbacks = Vec::new();
        let mut item = |label, action: fn() -> Action| {
            let item = MenuItem::new(label, true, None);
            callbacks.push((item.id().clone(), action));
            item
        };
        let views = Submenu::new("Open View", true);
        views.append(&item("Home", || Action::Show))?;
        views.append(&item("Dashboard", || Action::Dashboard(None)))?;
        views.append(&item("Projects", || Action::Projects(ProjectRange::Today)))?;
        views.append(&item("Sessions", || Action::Sessions))?;
        views.append(&item("Limits", || Action::CodexLimits))?;
        views.append(&item("Trends", || Action::Dashboard(Some(Period::Last30))))?;
        views.append(&item("Status", || Action::ProviderStatus))?;
        let commands = Self {
            refresh: item("Refresh Now", || Action::Refresh),
            views,
            settings: item("Settings…", || Action::Settings),
            quit: item("Quit", || Action::Quit),
        };
        Ok((commands, callbacks))
    }

    fn menu(&self, rows: &[MenuItem]) -> tray_icon::menu::Result<Menu> {
        let menu = Menu::new();
        menu.append(&self.refresh)?;
        menu.append(&self.views)?;
        menu.append(&PredefinedMenuItem::separator())?;
        for row in rows {
            menu.append(row)?;
        }
        if !rows.is_empty() {
            menu.append(&PredefinedMenuItem::separator())?;
        }
        menu.append(&self.settings)?;
        menu.append(&self.quit)?;
        Ok(menu)
    }
}

pub(super) struct Surface {
    icon: TrayIcon,
    commands: MenuCommands,
    readouts: Vec<MenuItem>,
    settings: Settings,
    last_currency: Option<currency::Display>,
    expiry: Option<Instant>,
    tooltip_retry: Option<Instant>,
    dirty: bool,
    pub(super) rows: Vec<String>,
}

impl Surface {
    pub(super) fn new(
        ctx: &Context,
        sender: &Sender<Action>,
        root: &Path,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (commands, callbacks) = MenuCommands::new()?;

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(commands.menu(&[])?))
            .with_menu_on_left_click(false)
            .with_tooltip(TITLE)
            .with_icon(Icon::from_rgba(icon_pixels(), 32, 32)?)
            .build()?;
        let menu_ctx = ctx.clone();
        let menu_sender = sender.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some((_, action)) = callbacks.iter().find(|(id, _)| *id == event.id) {
                dispatch(&menu_sender, &menu_ctx, action());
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
            settings: Settings::open(root),
            last_currency: None,
            expiry: None,
            tooltip_retry: None,
            dirty: true,
            rows: Vec::new(),
        })
    }

    pub(super) fn settings_ui(&mut self, ui: &mut Ui) -> bool {
        let quota = self.shows_quota();
        if self.settings.ui(ui, &self.rows) {
            self.invalidate();
            ui.ctx().request_repaint();
        }
        quota != self.shows_quota()
    }

    pub(super) fn shows_quota(&self) -> bool {
        self.settings.saved.quota
    }

    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn update<'a>(
        &mut self,
        ctx: &Context,
        currency: currency::Display,
        quota: Option<Observation>,
        usage: impl FnOnce() -> UsageView<'a>,
    ) -> bool {
        let now = Instant::now();
        if let Some(retry) = self.tooltip_retry {
            if now >= retry {
                self.update_tooltip(ctx);
            } else {
                ctx.request_repaint_after(retry - now);
            }
        }
        if !self.dirty
            && self.last_currency == Some(currency)
            && self.expiry.is_none_or(|expiry| now < expiry)
        {
            if let Some(expiry) = self.expiry {
                ctx.request_repaint_after(expiry - now);
            }
            return false;
        }
        let layout = self.settings.saved;
        let (windows, expiry) =
            quota
                .as_ref()
                .filter(|_| layout.quota)
                .map_or((None, None), |quota| {
                    let (windows, expiry) = quota.current(Utc::now());
                    (Some(windows), expiry)
                });
        if let Some(delay) = expiry {
            ctx.request_repaint_after(delay);
        }
        self.expiry = expiry.map(|delay| now + delay);
        self.dirty = false;
        self.last_currency = Some(currency);
        let usage = usage();
        let usage = if layout.period == Period::Month && layout.shows_usage() {
            usage.selected_range(layout.period).1
        } else {
            usage.range(layout.period, None)
        };
        let rows = layout.readouts(usage, currency, windows.into_iter().flatten());
        self.set_readouts(rows, ctx)
    }

    fn set_readouts(&mut self, rows: Vec<String>, ctx: &Context) -> bool {
        if self.rows == rows {
            return false;
        }
        if self.rows.len() != rows.len() {
            let readouts: Vec<_> = rows
                .iter()
                .map(|row| MenuItem::new(row, false, None))
                .collect();
            let Ok(menu) = self.commands.menu(&readouts) else {
                return false;
            };
            self.icon.set_menu(Some(Box::new(menu)));
            self.readouts = readouts;
        } else {
            for ((item, previous), next) in self.readouts.iter().zip(&self.rows).zip(&rows) {
                if previous != next {
                    item.set_text(next);
                }
            }
        }
        self.rows = rows;
        self.update_tooltip(ctx);
        true
    }

    fn update_tooltip(&mut self, ctx: &Context) {
        self.tooltip_retry = if self.icon.set_tooltip(Some(tooltip(&self.rows))).is_ok() {
            None
        } else {
            let delay = Duration::from_secs(5);
            ctx.request_repaint_after(delay);
            Some(Instant::now() + delay)
        };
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
        let (commands, callbacks) = MenuCommands::new().unwrap();
        let initial = commands.menu(&[]).unwrap();
        let original_ids = view_ids(&initial, 5);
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
        assert_eq!(view_ids(&expanded, 11), original_ids);
        let collapsed = commands.menu(&[]).unwrap();
        drop(expanded);
        assert_eq!(view_ids(&collapsed, 5), original_ids);

        let mut names = Vec::new();
        for item in commands.views.items() {
            let MenuItemKind::MenuItem(item) = item else {
                panic!("Expected a working tray command");
            };
            let (_, action) = callbacks.iter().find(|(id, _)| id == item.id()).unwrap();
            let name = item.text();
            assert!(
                matches!(
                    (name.as_str(), action()),
                    ("Home", Action::Show)
                        | ("Dashboard", Action::Dashboard(None))
                        | ("Projects", Action::Projects(ProjectRange::Today))
                        | ("Sessions", Action::Sessions)
                        | ("Limits", Action::CodexLimits)
                        | ("Trends", Action::Dashboard(Some(Period::Last30)))
                        | ("Status", Action::ProviderStatus)
                ),
                "Incorrect route for {name}"
            );
            names.push(name);
        }
        assert_eq!(
            names,
            [
                "Home",
                "Dashboard",
                "Projects",
                "Sessions",
                "Limits",
                "Trends",
                "Status"
            ]
        );
    }

    #[test]
    fn readout_distinguishes_unavailable_and_zero_and_marks_partial_cost() {
        let layout = Layout::default();
        let settings = currency::Settings::open(Path::new("nonexistent-benchmark-profile"));
        let display = settings.display();
        let rows = |totals, pricing| {
            layout.readouts(RangeUsage { totals, pricing }, display, std::iter::empty())
        };
        assert_eq!(
            rows(None, None),
            ["Today · Usage unavailable · Cost unavailable"]
        );
        let report = ModelReport {
            day: Utc::now().date_naive(),
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
        };
        assert_eq!(
            rows(Some([0; Tool::ALL.len()]), Some(&report)),
            ["Today · 0 tokens · $0.00 USD"]
        );
        let priced = ModelReport {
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
        };
        assert_eq!(
            rows(Some(crate::usage::core_counts(100, 0)), Some(&priced)),
            ["Today · 100 tokens · $0.05 USD (partial)"]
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

use super::appearance::Palette;
use super::dashboard_attribution as attribution;
use super::dashboard_details::Item;
use super::dashboard_drawer::{self as drawer, Mark};
use super::home::session_rows::{state_mark, state_name};
use super::model_settings::Aliases;
use super::sessions::{RowLive, model_text, paint_status};
use super::{currency, detail_tokens, device_work, motion, session_settings, token_rate};
use crate::desktop_locale::{self, Language, Text, phrase};
use crate::desktop_look::{self, Look, bold, bold_font, rows as controls, scaled};
use crate::projects::Project;
use crate::session_activity::{Setup, State};
use crate::session_history::GroupKind;
use crate::usage::{ByTool, HomeSession, SessionCost, Tool, WorkEntry, WorkReport};
use chrono::{DateTime, TimeDelta, Utc};
use eframe::egui::{self, Align2, FontId, RichText, Ui, pos2, vec2};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const ROW_LIMIT: usize = 12;
/// Live Flow shows more rows than the list.
pub(super) const KEPT: usize = 40;
const TOOL_MARKS: usize = 3;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    All,
    Running,
    Workspaces,
    Devices,
}

#[derive(Default)]
pub(super) struct View {
    mode: Mode,
    /// The list was asked for from Live Flow.
    reveal: bool,
    pub(super) rows: Rows,
}

#[derive(Clone, Copy)]
pub(super) struct Data<'a> {
    pub(super) report: Option<&'a Arc<WorkReport>>,
    pub(super) error: bool,
    pub(super) totals: Option<ByTool<u128>>,
    pub(super) range_total: Option<u128>,
    pub(super) range_cost: Option<(f64, u128, u128)>,
    pub(super) parts: Option<[u128; 5]>,
    pub(super) attribution: Option<&'a attribution::Frame>,
    pub(super) live: &'a Arc<[HomeSession]>,
    /// Whether the range includes what runs now.
    pub(super) current: bool,
    pub(super) rate: Option<f64>,
    pub(super) aliases: &'a Aliases,
    /// The chosen devices, unless that is only this one.
    pub(super) devices: Option<&'a [device_work::Device]>,
    pub(super) display: currency::Display,
    pub(super) now: DateTime<Utc>,
}

impl Data<'_> {
    pub(super) fn total(&self) -> Option<u128> {
        self.range_total
    }

    pub(super) fn rate_text(&self, ui: &Ui) -> Option<String> {
        let rate = self.rate.filter(|rate| *rate > 0.0)?;
        Some(format!("{} tok/s", token_rate::amount(ui, rate)))
    }

    pub(super) fn device_name(&self, owner: Option<&str>) -> Option<&str> {
        match owner {
            None => Some(super::devices::computer_name()),
            Some(owner) => self
                .device(Some(owner))?
                .name
                .as_ref()
                .map(|(_, name)| name.as_str()),
        }
    }

    pub(super) fn device(&self, owner: Option<&str>) -> Option<&device_work::Device> {
        self.devices?
            .iter()
            .find(|device| device.name.as_ref().map(|(id, _)| id.as_str()) == owner)
    }
}

/// What the rows came from, with each live item's state and whether it finished.
struct Source {
    report: Arc<WorkReport>,
    live: Arc<[HomeSession]>,
    local_states: Vec<(State, bool)>,
    remote_states: BTreeMap<usize, (State, bool)>,
}

/// The first rows of the list and of Live Flow, matched with live activity.
/// Worked out again only when a report or an activity state changes.
#[derive(Default)]
pub(super) struct Rows {
    source: Option<Source>,
    /// Goes up each time the rows are worked out.
    pub(super) version: u64,
    pub(super) top: Vec<Row>,
    /// How many rows run or wait, which come before the others.
    pub(super) active: usize,
    /// Active rows of each workspace, by its position in the report.
    pub(super) active_in: BTreeMap<usize, usize>,
    active_workspace: Option<usize>,
    /// The live item of each session, by its position in the report.
    live: BTreeMap<usize, usize>,
}

pub(super) struct Row {
    /// Position in the report's entries.
    pub(super) entry: usize,
    pub(super) state: State,
    pub(super) finished: bool,
}

impl Rows {
    pub(super) fn update(&mut self, data: &Data<'_>, ctx: &egui::Context) {
        let Some(report) = data.report else {
            *self = Self {
                version: self.version,
                ..Self::default()
            };
            return;
        };
        let live = data.live.iter().filter(|_| data.current);
        let states: Vec<_> = live
            .map(|item| (item.state(data.now), item.finished(data.now)))
            .collect();
        let mut remote = BTreeMap::new();
        let mut next = None;
        if data.current {
            for (&index, activity) in &report.remote_activity {
                let device = data.device(report.sessions[index].owner.as_deref());
                let observed = device
                    .filter(|device| !device.stale)
                    .and_then(|device| device.observed_at);
                let Some(observed) = observed else { continue };
                let expiry =
                    (activity.at + TimeDelta::minutes(10)).min(observed + TimeDelta::minutes(2));
                if activity.at > data.now + TimeDelta::seconds(30)
                    || observed > data.now + TimeDelta::seconds(30)
                    || expiry <= data.now
                {
                    continue;
                }
                let now_ms = data.now.timestamp_millis();
                let seen = activity
                    .seen
                    .filter(|(_, at)| (0..30_000).contains(&(now_ms - at)));
                if let Some((state, _)) = seen.filter(|(state, _)| *state != State::Idle) {
                    remote.insert(index, (state, false));
                } else if activity.known {
                    remote.insert(index, (activity.state, activity.finished));
                } else {
                    continue;
                }
                next = Some(next.map_or(expiry, |current: DateTime<Utc>| current.min(expiry)));
            }
        }
        if let Some(wait) = next.and_then(|expiry| (expiry - data.now).to_std().ok()) {
            ctx.request_repaint_after(wait);
        }
        let known = self.source.as_ref().is_some_and(|old| {
            Arc::ptr_eq(&old.report, report)
                && Arc::ptr_eq(&old.live, data.live)
                && old.local_states == states
                && old.remote_states == remote
        });
        if !known {
            *self = Self {
                version: self.version + 1,
                ..Self::new(report, data.live, states, remote)
            };
        }
    }

    fn new(
        report: &Arc<WorkReport>,
        items: &Arc<[HomeSession]>,
        states: Vec<(State, bool)>,
        remote: BTreeMap<usize, (State, bool)>,
    ) -> Self {
        let positions: BTreeMap<_, _> = items
            .iter()
            .zip(&states)
            .enumerate()
            .map(|(item, (live, _))| ((live.key.0, live.key.1.as_str()), item))
            .collect();
        let sessions = report.sessions.iter().enumerate();
        let live: BTreeMap<_, _> = sessions
            .filter_map(|(row, data)| {
                if data.owner.is_some() {
                    return None;
                }
                let key = (data.session.tool, data.session.id.as_str());
                Some((row, *positions.get(&key)?))
            })
            .collect();
        let state = |row: &usize| {
            live.get(row)
                .map(|&item| states[item])
                .or_else(|| remote.get(row).copied())
                .unwrap_or((State::Idle, false))
        };
        let mut top: Vec<_> = report
            .entries
            .iter()
            .enumerate()
            .map(|(position, entry)| {
                let own = |wanted| entry.members.iter().any(|row| state(row).0 == wanted);
                let active = [State::Running, State::Waiting]
                    .into_iter()
                    .find(|&state| own(state));
                Row {
                    entry: position,
                    state: active.unwrap_or(State::Idle),
                    finished: active.is_none() && state(&entry.members[0]).1,
                }
            })
            .collect();
        let active = top.iter().filter(|row| row.state != State::Idle).count();
        let order = |row: &Row| {
            let entry = &report.entries[row.entry];
            let first = &report.sessions[entry.members[0]];
            let state = match row.state {
                State::Running => 0,
                State::Waiting => 1,
                State::Idle if row.finished => 2,
                State::Idle => 3,
            };
            (
                (
                    state,
                    Reverse(report.usage(entry).seen_ms()),
                    Reverse(report.tokens(entry)),
                ),
                (&first.title, first.session.tool, &first.session.id),
            )
        };
        // Every active row counts towards its workspace, also one below the limit.
        let running: BTreeSet<_> = live
            .keys()
            .chain(remote.keys())
            .filter(|row| state(row).0 != State::Idle)
            .map(|&row| {
                let session = &report.sessions[row].session;
                (session.tool, session.id.as_str())
            })
            .collect();
        let mut places = BTreeMap::new();
        for (index, project) in report.projects.rows.iter().enumerate() {
            for key in project.session_keys().filter(|key| running.contains(key)) {
                // A session that moved between folders doesn't say where it runs now.
                places
                    .entry(key)
                    .and_modify(|place| *place = None)
                    .or_insert(Some(index));
            }
        }
        let place = |row: &usize| {
            let session = &report.sessions[*row].session;
            *places.get(&(session.tool, session.id.as_str()))?
        };
        let mut active_in = BTreeMap::new();
        for row in top.iter().filter(|row| row.state != State::Idle) {
            let members = report.entries[row.entry].members.iter();
            for workspace in members.filter_map(place).collect::<BTreeSet<_>>() {
                *active_in.entry(workspace).or_default() += 1;
            }
        }
        top.sort_unstable_by(|a, b| order(a).cmp(&order(b)));
        let first = top.iter().filter(|row| row.state != State::Idle);
        let active_workspace = first
            .flat_map(|row| &report.entries[row.entry].members)
            .find_map(place);
        Self {
            top,
            active,
            active_in,
            active_workspace,
            live,
            source: Some(Source {
                report: Arc::clone(report),
                live: Arc::clone(items),
                local_states: states,
                remote_states: remote,
            }),
            version: 0,
        }
    }

    /// What a session, by its position in the report, does now.
    pub(super) fn state(&self, session: usize) -> State {
        let Some(source) = &self.source else {
            return State::Idle;
        };
        self.live
            .get(&session)
            .map(|&item| source.local_states[item].0)
            .or_else(|| source.remote_states.get(&session).map(|(state, _)| *state))
            .unwrap_or(State::Idle)
    }

    /// The live item of a row that is one conversation, and the row's model with its effort.
    pub(super) fn describe<'a>(
        &self,
        ui: &Ui,
        data: &Data<'a>,
        report: &WorkReport,
        entry: &WorkEntry,
    ) -> (Option<RowLive<'a>>, String) {
        let usage = report.usage(entry);
        let language = desktop_locale::language(ui);
        if !matches!(entry.kind, None | Some(GroupKind::Subagents)) {
            return (
                None,
                model_text(language, usage, &Setup::default(), data.aliases),
            );
        }
        let head = entry.members[0];
        let item = self.live(data, head);
        if let Some(wait) = item.and_then(|item| item.changes_after(data.now)) {
            ui.ctx().request_repaint_after(wait);
        }
        let live = self.row_live(data, head);
        let latest = live.and_then(|live| live.setup);
        let latest = latest.filter(|setup| **setup != Setup::default());
        let setup = latest.unwrap_or(&report.setups[head]);
        (live, model_text(language, usage, setup, data.aliases))
    }

    /// The model of one session of a group, with its effort.
    pub(super) fn member_model(
        &self,
        ui: &Ui,
        data: &Data<'_>,
        report: &WorkReport,
        session: usize,
    ) -> String {
        let live = self.live(data, session);
        let live = live.map(|item| RowLive::of(item, data.now));
        let latest = live.and_then(|live| live.setup);
        let latest = latest.filter(|setup| **setup != Setup::default());
        let setup = latest.unwrap_or(&report.setups[session]);
        let usage = &report.sessions[session].session;
        model_text(desktop_locale::language(ui), usage, setup, data.aliases)
    }

    /// What a row shows of its session while it is live, also on another device.
    pub(super) fn row_live<'a>(&self, data: &Data<'a>, session: usize) -> Option<RowLive<'a>> {
        if let Some(item) = self.live(data, session) {
            return Some(RowLive::of(item, data.now));
        }
        let source = self.source.as_ref()?;
        let &(state, finished) = source.remote_states.get(&session)?;
        let activity = source.report.remote_activity.get(&session)?;
        let shown = state != State::Idle || finished;
        let context = activity.context.filter(|_| shown);
        Some(RowLive::shared(state, context, activity.cache, data.now))
    }

    pub(super) fn live<'a>(&self, data: &Data<'a>, session: usize) -> Option<&'a HomeSession> {
        data.live.get(*self.live.get(&session)?)
    }
}

pub(super) fn cost_text(
    language: Language,
    display: currency::Display,
    cost: &SessionCost,
) -> String {
    if cost.usd == 0.0 && cost.unpriced > 0 {
        "—".to_owned()
    } else {
        display.dashboard_cost(language, cost.usd)
    }
}

pub(super) fn entry_title<'a>(
    language: Language,
    report: &'a WorkReport,
    entry: &WorkEntry,
) -> &'a str {
    match entry.kind {
        None | Some(GroupKind::Subagents) => &report.sessions[entry.members[0]].title,
        Some(GroupKind::Reviews) => language.text(Text::DashboardReviews),
        Some(kind) => kind.name(),
    }
}

/// How many sessions a group has.
pub(super) fn badge(language: Language, entry: &WorkEntry) -> Option<String> {
    let members = entry.members.len();
    let (text, count) = match entry.kind? {
        GroupKind::Subagents => (Text::DashboardSubagents, members - 1),
        GroupKind::Reviews => (Text::DashboardReviewRuns, members),
        GroupKind::GrokBot => (Text::DashboardActivityRecords, members),
    };
    let count = language.count(count as u128);
    Some(language.text(text).replace("{count}", &count))
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Evidence {
    tokens: u128,
    session_count: usize,
    workspace_count: usize,
    sessions: Vec<(Tool, u64, f64, u64)>,
    workspaces: Vec<(u64, usize)>,
}

impl Evidence {
    pub(super) fn from_report(
        report: &WorkReport,
        live: &[HomeSession],
        now: DateTime<Utc>,
    ) -> Self {
        let (rows, session_count) = ranked(report, live, now, false, ROW_LIMIT);
        Self {
            tokens: report.projects.totals.into_iter().sum(),
            session_count,
            workspace_count: report.projects.rows.len(),
            sessions: rows
                .into_iter()
                .map(|(row, _)| {
                    let session = &row.session;
                    (
                        session.tool,
                        session.total(),
                        session.local_cost.usd,
                        session.local_cost.unpriced,
                    )
                })
                .collect(),
            workspaces: report
                .projects
                .rows
                .iter()
                .take(ROW_LIMIT)
                .map(|row| (row.tokens.total(), row.session_count()))
                .collect(),
        }
    }
}

impl View {
    /// Shows every session, and brings the list into view with the next frame.
    pub(super) fn show_all(&mut self) {
        self.mode = Mode::All;
        self.reveal = true;
    }

    /// Returns the row that was clicked and its control.
    pub(super) fn draw(&mut self, ui: &mut Ui, data: &Data<'_>) -> Option<(Item, egui::Id)> {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let (heading, empty) = match self.mode {
            Mode::All => (Text::Sessions, Text::DashboardNoSessions),
            Mode::Running => (Text::Sessions, Text::DashboardNoRunning),
            Mode::Workspaces => (Text::DashboardWorkspaces, Text::DashboardNoWorkspaces),
            Mode::Devices => (Text::DashboardDevices, Text::DashboardNoUsage),
        };
        let complete = data
            .report
            .is_some_and(|report| data.totals == Some(report.projects.totals));
        let rows = match self.mode {
            Mode::All => data.report.map_or(0, |report| report.entries.len()),
            Mode::Running => self.rows.active,
            Mode::Workspaces => data.report.map_or(0, |report| report.projects.rows.len()),
            Mode::Devices => data.devices.map_or(1, <[_]>::len),
        };
        // An empty list only says so when the records cover the whole range.
        let ghosts = rows == 0
            && (self.mode == Mode::Devices
                || data.report.is_some() && (complete || self.mode == Mode::Running));
        let summary = if ghosts {
            language.text(empty).to_owned()
        } else if self.mode == Mode::Devices {
            match data.devices {
                Some(devices) => {
                    let online = devices.iter().filter(|device| !device.stale).count();
                    format!("{online}/{}", devices.len())
                }
                None => language.count(rows as u128),
            }
        } else if self.mode == Mode::Workspaces {
            language.count(rows.min(ROW_LIMIT) as u128)
        } else {
            match (self.rows.active, data.report) {
                (_, None) => String::new(),
                (0, Some(report)) if report.conversation_count() == 0 => String::new(),
                (0, Some(report)) => language.count(report.conversation_count() as u128),
                (active, _) => active_text(language, active),
            }
        };
        if std::mem::take(&mut self.reveal) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        controls::strip_row(ui, 10.0, |ui| {
            ui.label(bold(ui, language.text(heading)).size(scaled(ui, 12.0)));
            if !summary.is_empty() {
                let summary = RichText::new(summary).size(scaled(ui, 11.0));
                ui.label(summary.color(palette.readable()));
            }
            let options = [
                (Mode::All, Text::DashboardAttributionAll),
                (Mode::Running, Text::DashboardWorkRunning),
                (Mode::Workspaces, Text::DashboardWorkspaces),
                (Mode::Devices, Text::DashboardDevices),
            ]
            .map(|(mode, label)| (mode, language.text(label)));
            let names = options.map(|(_, name)| name);
            controls::push_right(ui, controls::segments_width(ui, 10.0, names));
            controls::segments(ui, 10.0, &mut self.mode, &options);
        });
        ui.add_space(9.0);
        if self.mode == Mode::Devices {
            if let Some(devices) = data.devices {
                return device_work::device_rows(ui, devices);
            }
            return self.device_row(ui, data);
        }
        let Some(report) = data.report else {
            ui.small(language.text(if data.error {
                Text::UsageUnavailable
            } else {
                Text::CollectingUsage
            }));
            return None;
        };
        if !complete {
            ui.small(language.text(Text::DashboardHistoryScope));
        }
        if ghosts {
            drawer::ghost_rows(ui, 4, SESSION_ROW, ghost_row);
            return None;
        }
        if rows == 0 {
            ui.small(language.text(Text::UsageUnavailable));
            return None;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        if self.mode == Mode::Workspaces {
            return self.workspaces(ui, data, report);
        }
        let mut open = None;
        let shown = match self.mode {
            Mode::Running => &self.rows.top[..self.rows.active],
            _ => &self.rows.top[..],
        };
        // Only the rows in view are laid out, however many the range has.
        // The background of a row under the pointer is wider than the list.
        let beside = vec2(drawer::INSET.x, 0.0);
        let room = ui.available_rect_before_wrap().expand2(beside);
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(room));
        egui::ScrollArea::vertical()
            .id_salt(("work-sessions", self.mode as u8))
            .content_margin(beside)
            .max_height(scaled(ui, SESSIONS_HEIGHT))
            // Or it only takes what the window has left below it.
            .min_scrolled_height(scaled(ui, SESSIONS_HEIGHT))
            .show_rows(
                &mut list,
                scaled(ui, SESSION_ROW),
                shown.len(),
                |ui, range| {
                    for index in range {
                        let row = &shown[index];
                        if index > 0 {
                            divider(ui);
                        }
                        let entry = &report.entries[row.entry];
                        let key = &report.sessions[entry.members[0]].session.id;
                        let click = motion::reorder(ui, key, index, |ui| {
                            self.session_row(ui, data, report, row)
                        });
                        open = click.or(open.take());
                    }
                },
            );
        ui.advance_cursor_after_rect(list.min_rect().shrink2(beside));
        open
    }

    fn session_row(
        &self,
        ui: &mut Ui,
        data: &Data<'_>,
        report: &WorkReport,
        row: &Row,
    ) -> Option<(Item, egui::Id)> {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let entry = &report.entries[row.entry];
        let tool = report.sessions[entry.members[0]].session.tool;
        let usage = report.usage(entry);
        let title = entry_title(language, report, entry);
        let (live, model) = self.rows.describe(ui, data, report, entry);
        let owner = report
            .entry_device(entry)
            .flatten()
            .and_then(|id| data.device_name(Some(id)));
        let sub = [owner, report.project(entry), Some(model.as_str())];
        let sub: Vec<_> = sub
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        let sub = sub.join(" · ");
        let badge = badge(language, entry);
        let context = live.and_then(|live| live.context);
        let cache = live
            .and_then(|live| live.cache_minutes)
            .filter(|_| context.is_none())
            .map(|minutes| {
                let text = language.text(Text::DashboardCacheBadge);
                text.replace("{minutes}", &minutes.to_string())
            });
        let used =
            context.map(|context| format!("{}%", session_settings::context_percent(ui, context)));
        let (tokens, cost) = figures(ui, data, report.tokens(entry), &usage.local_cost);
        let name = [
            Some(title),
            state_name(row.state, row.finished).map(|name| phrase(ui, name)),
            Some(sub.as_str()),
            badge.as_deref(),
            used.as_deref(),
            cache.as_deref(),
            Some(tokens.as_str()),
            Some(cost.as_str()),
        ];
        let name = name.into_iter().flatten().filter(|part| !part.is_empty());
        let name = name.collect::<Vec<_>>().join(" · ");
        let item = Item::entry(report, entry);
        let id = ("work-session", format!("{item:?}"));
        let click = drawer::click_row(ui, id, SESSION_ROW, &name);

        // The scroll bar has room beside the figures.
        let rect = click.rect.shrink2(vec2(8.0, 7.0));
        let rect = rect.with_max_x(rect.right() - 4.0);
        let middle = rect.center().y;
        let mark = pos2(rect.left() + 7.0, middle);
        Mark::tool(tool).paint(ui, mark, 14.0, click.hovered());
        state_mark(
            ui,
            pos2(rect.left() + 24.0, middle),
            row.state,
            row.finished,
            palette,
        );
        let left = rect.left() + 39.0;
        let right = paint_figures(ui, rect, &tokens, &cost) - 10.0;
        drawer::text(
            ui,
            pos2(left, rect.top()),
            Align2::LEFT_TOP,
            title,
            bold_font(ui, 12.0),
            palette.text,
            right - left,
        );
        let small = desktop_look::font(ui, 10.5);
        let width = |text: &str, font: FontId| {
            let galley = ui
                .painter()
                .layout_no_wrap(text.to_owned(), font, palette.text);
            galley.size().x
        };
        let note = desktop_look::font(ui, 9.5);
        let badge_width = |text: &String| width(text, note.clone()) + 15.0;
        let meter = used.as_ref().map(|_| width("100%", small.clone()) + 24.0);
        let extras = badge.as_ref().map_or(0.0, badge_width)
            + cache.as_ref().map_or(0.0, badge_width)
            + meter.map_or(0.0, |meter| meter + 5.0);
        let line = rect.bottom() - 7.0;
        let sub = drawer::text(
            ui,
            pos2(left, line),
            Align2::LEFT_CENTER,
            &sub,
            small.clone(),
            palette.readable(),
            (right - left - extras).max(24.0),
        );
        let mut x = if sub.width() > 0.0 {
            sub.right() + 5.0
        } else {
            left
        };
        if let Some(badge) = badge {
            let fill = Look::of(ui).overlay(0.08);
            x = drawer::pill(ui, pos2(x, line), &badge, palette.secondary, fill) + 5.0;
        }
        if let (Some(live), Some(_)) = (live, meter) {
            let corner = pos2(right, line - small.size * 0.6);
            paint_status(ui, corner, &small, live, palette);
        } else if let Some(cache) = cache {
            let color = palette.success();
            drawer::pill(ui, pos2(x, line), &cache, color, color.gamma_multiply(0.14));
        }
        click.clicked().then_some((item, click.id))
    }

    fn workspaces(
        &self,
        ui: &mut Ui,
        data: &Data<'_>,
        report: &WorkReport,
    ) -> Option<(Item, egui::Id)> {
        let rows = &report.projects.rows;
        let largest = rows.iter().map(|project| project.tokens.total()).max();
        let largest = largest.unwrap_or(1).max(1);
        let mut open = None;
        let visible: Vec<_> = rows
            .iter()
            .take(ROW_LIMIT)
            .map(|project| (project, workspace_devices(data, project)))
            .collect();
        let names: BTreeSet<_> = visible
            .iter()
            .flat_map(|(_, devices)| devices.iter().map(|(name, _)| *name))
            .collect();
        let show_devices = names.len() > 1;
        for (index, (project, devices)) in visible.into_iter().enumerate() {
            if index > 0 {
                divider(ui);
            }
            let active = self.rows.active_in.get(&index).copied().unwrap_or(0);
            let click = motion::reorder(ui, &project.key, index, |ui| {
                let devices = if show_devices { &devices[..] } else { &[] };
                workspace_row(ui, data, project, active, largest, devices)
            });
            if click.clicked() {
                open = Some((Item::Workspace(project.key.clone()), click.id));
            }
        }
        open
    }

    fn device_row(&self, ui: &mut Ui, data: &Data<'_>) -> Option<(Item, egui::Id)> {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let name = super::devices::computer_name();
        let you = language.text(Text::DashboardYou);
        let active = self.rows.active;
        let workspace = data
            .report
            .zip(self.rows.active_workspace)
            .map(|(report, place)| report.projects.rows[place].name.as_str());
        let parts = [
            (active > 0).then(|| active_text(language, active)),
            data.rate_text(ui),
            Some(workspace.unwrap_or(super::system::NAME).to_owned()),
        ];
        let sub = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let total = data.total();
        let units = detail_tokens::Mode::read(ui);
        let tokens = total.map_or_else(
            || "—".to_owned(),
            |total| units.compact_count(total, language),
        );
        let known = total.is_some_and(|total| total > 0);
        let share = if known { "100%" } else { "—" };
        let label = format!("{name} · {sub} · {tokens} · {share}");
        let click = drawer::click_row(ui, "work-device", 53.0, &label);
        let rect = click.rect.shrink2(vec2(8.0, 7.0));
        let icon = pos2(rect.left() + 7.0, rect.center().y);
        Mark::Device.paint(ui, icon, 13.0, false);
        if active > 0 {
            let dot = icon + vec2(6.0, -6.0);
            ui.painter().circle_filled(dot, 2.5, palette.success());
        }
        let left = rect.left() + 24.0;
        let right = paint_figures(ui, rect, &tokens, share) - 10.0;
        let font = desktop_look::font(ui, 12.0);
        let at = pos2(left, rect.top());
        let title = drawer::text(
            ui,
            at,
            Align2::LEFT_TOP,
            name,
            font,
            palette.text,
            right - left - 60.0,
        );
        let fill = Look::of(ui).overlay(0.08);
        let at = pos2(title.right() + 6.0, title.center().y);
        drawer::pill(ui, at, you, palette.secondary, fill);
        drawer::text(
            ui,
            pos2(left, rect.top() + scaled(ui, 24.0)),
            Align2::LEFT_CENTER,
            &sub,
            desktop_look::font(ui, 10.5),
            palette.readable(),
            right - left,
        );
        let track =
            egui::Rect::from_min_max(pos2(left, rect.bottom() - 3.5), pos2(right, rect.bottom()));
        drawer::bar(ui, track, if known { 1.0 } else { 0.0 }, palette.accent);
        click.clicked().then_some((Item::Device, click.id))
    }
}

const SESSION_ROW: f32 = 47.0;
const SESSIONS_HEIGHT: f32 = 540.0;

pub(super) fn active_text(language: Language, count: usize) -> String {
    let count = language.count(count as u128);
    let text = language.text(Text::DashboardActiveCount);
    text.replace("{count}", &count)
}

/// A line that fades out at both ends.
fn divider(ui: &Ui) {
    let row = ui.available_rect_before_wrap();
    let color = Look::of(ui).line(0.075);
    let mut line = egui::Mesh::default();
    for (part, color) in [
        (0.0, egui::Color32::TRANSPARENT),
        (0.15, color),
        (0.85, color),
        (1.0, egui::Color32::TRANSPARENT),
    ] {
        let x = row.left() + row.width() * part;
        let next = line.vertices.len() as u32;
        line.colored_vertex(pos2(x, row.top()), color);
        line.colored_vertex(pos2(x, row.top() + 1.0), color);
        if next > 0 {
            line.add_triangle(next - 2, next - 1, next);
            line.add_triangle(next - 1, next, next + 1);
        }
    }
    ui.painter().add(line);
}

fn figures(ui: &Ui, data: &Data<'_>, tokens: u64, cost: &SessionCost) -> (String, String) {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    (
        units.compact_count(tokens.into(), language),
        cost_text(language, data.display, cost),
    )
}

/// Tokens over cost at the right of a row. Returns where they start.
pub(super) fn paint_figures(ui: &Ui, rect: egui::Rect, tokens: &str, cost: &str) -> f32 {
    let palette = Palette::workspace(ui);
    let width = rect.width() * 0.4;
    let tokens = drawer::text(
        ui,
        rect.right_top(),
        Align2::RIGHT_TOP,
        tokens,
        bold_font(ui, 12.0),
        palette.text,
        width,
    );
    let cost = drawer::text(
        ui,
        pos2(rect.right(), rect.top() + scaled(ui, 25.0)),
        Align2::RIGHT_CENTER,
        cost,
        desktop_look::font(ui, 10.5),
        palette.readable(),
        width,
    );
    tokens.left().min(cost.left())
}

type WorkspaceDevice<'a> = (&'a str, Option<&'a device_work::Device>);

fn workspace_devices<'a>(data: &'a Data<'_>, project: &Project) -> Vec<WorkspaceDevice<'a>> {
    let remote: u128 = project
        .devices
        .values()
        .map(|&tokens| u128::from(tokens))
        .sum();
    let here = u128::from(project.tokens.total()).saturating_sub(remote);
    let mut devices: Vec<_> = project
        .devices
        .iter()
        .filter_map(|(id, &tokens)| {
            if tokens == 0 {
                return None;
            }
            let peer = data.device(Some(id))?;
            let (_, name) = peer.name.as_ref()?;
            Some((u128::from(tokens), (name.as_str(), Some(peer))))
        })
        .collect();
    if here > 0 {
        devices.push((here, (super::devices::computer_name(), None)));
    }
    devices.sort_by_key(|&(tokens, (name, _))| (Reverse(tokens), name));
    devices.into_iter().map(|(_, device)| device).collect()
}

fn workspace_row(
    ui: &mut Ui,
    data: &Data<'_>,
    project: &Project,
    active: usize,
    largest: u64,
    devices: &[WorkspaceDevice<'_>],
) -> egui::Response {
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    let total = project.tokens.total();
    let mut tools: Vec<_> = project
        .tools
        .iter()
        .map(|(&tool, tokens)| (tool, tokens.total()))
        .filter(|(_, tokens)| *tokens > 0)
        .collect();
    tools.sort_by_key(|&(tool, tokens)| (Reverse(tokens), tool.name()));
    let percent = |tokens: u64| {
        let percent = 100.0 * tokens as f64 / total as f64;
        if percent < 1.0 {
            "<1%".to_owned()
        } else {
            format!("{percent:.0}%")
        }
    };
    let active = (active > 0).then(|| active_text(language, active));
    let (tokens, cost) = figures(ui, data, total, &project.cost);
    let mix = tools.iter();
    let mix = mix.map(|&(tool, tokens)| format!("{} {}", tool.name(), percent(tokens)));
    let name = std::iter::once(project.name.clone())
        .chain(devices.iter().map(|(name, _)| (*name).to_owned()))
        .chain(active.clone())
        .chain([mix.collect::<Vec<_>>().join(", ")])
        .chain([tokens.clone(), cost.clone()])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let click = drawer::click_row(ui, ("work-workspace", &project.key), 53.0, &name);

    let rect = click.rect.shrink2(vec2(8.0, 7.0));
    let right = paint_figures(ui, rect, &tokens, &cost) - 10.0;
    let chip = active.as_ref().map_or(0.0, |text| {
        let font = desktop_look::font(ui, 9.5);
        let galley = ui
            .painter()
            .layout_no_wrap(text.clone(), font, palette.text);
        galley.size().x + 26.0
    });
    let title_room = (right - rect.left() - chip).max(0.0);
    let device_font = desktop_look::font(ui, 10.5);
    let extra = devices.len().saturating_sub(2);
    let count = (extra > 0).then(|| format!("+{extra}"));
    let count_space = if count.is_some() { 25.0 } else { 0.0 };
    let device_space: f32 = devices
        .iter()
        .take(2)
        .map(|(name, _)| {
            ui.painter()
                .layout_no_wrap((*name).into(), device_font.clone(), palette.secondary)
                .size()
                .x
                + 23.0
        })
        .sum();
    let device_room = (device_space + count_space).min(title_room * 0.45);
    let title = drawer::text(
        ui,
        rect.left_top(),
        Align2::LEFT_TOP,
        &project.name,
        bold_font(ui, 12.0),
        palette.text,
        title_room - device_room,
    );
    let mut x = title.right();
    let y = title.center().y;
    let per_device = (device_room - count_space) / devices.len().clamp(1, 2) as f32;
    if per_device >= 23.0 {
        for &(name, device) in devices.iter().take(2) {
            let mark = device.map_or(Mark::Device, |device| device_work::device_mark(ui, device));
            mark.paint(ui, pos2(x + 12.0, y), 10.0, false);
            let label = drawer::text(
                ui,
                pos2(x + 20.0, y),
                Align2::LEFT_CENTER,
                name,
                device_font.clone(),
                palette.readable(),
                per_device - 23.0,
            );
            x = label.right() + 3.0;
        }
        if let Some(count) = count {
            x = drawer::text(
                ui,
                pos2(x + 6.0, y),
                Align2::LEFT_CENTER,
                &count,
                device_font,
                palette.readable(),
                count_space - 6.0,
            )
            .right();
        }
    }
    if let Some(active) = active {
        drawer::live_chip(ui, pos2(x + 6.0, y), &active, palette.success());
    }
    let line = rect.top() + scaled(ui, 25.0);
    let small = desktop_look::font(ui, 10.5);
    let mut x = rect.left();
    for &(tool, tokens) in tools.iter().take(TOOL_MARKS) {
        let swatch = egui::Rect::from_center_size(pos2(x + 3.5, line), vec2(7.0, 2.5));
        ui.painter()
            .rect_filled(swatch, 1.25, palette.tool_color(tool));
        Mark::tool(tool).paint(ui, pos2(x + 16.25, line), 10.5, click.hovered());
        let share = drawer::text(
            ui,
            pos2(x + 25.5, line),
            Align2::LEFT_CENTER,
            &percent(tokens),
            small.clone(),
            palette.readable(),
            60.0,
        );
        x = share.right() + 10.0;
    }
    if tools.len() > TOOL_MARKS {
        let more = format!("+{}", tools.len() - TOOL_MARKS);
        let at = pos2(x, line);
        drawer::text(
            ui,
            at,
            Align2::LEFT_CENTER,
            &more,
            small,
            palette.readable(),
            40.0,
        );
    }
    let track = egui::Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.5), rect.max);
    drawer::bar(ui, track, 0.0, palette.accent);
    let scale = track.width() / largest as f32;
    let mut part = track;
    for (tool, tokens) in tools {
        part.set_width(tokens as f32 * scale);
        ui.painter()
            .rect_filled(part, 1.5, palette.tool_color(tool));
        part = part.translate(vec2(part.width(), 0.0));
    }
    click
}

fn ghost_row(ui: &Ui, rect: egui::Rect, ghost: drawer::Ghost) {
    let rect = rect.shrink2(vec2(0.0, 7.0));
    let (left, right) = (rect.left(), rect.right());
    let (title, sub) = if ghost.even {
        (112.0, 72.0)
    } else {
        (148.0, 96.0)
    };
    let (upper, lower) = (rect.top() + 8.0, rect.bottom() - 7.0);
    let icon = pos2(left, rect.center().y);
    ghost.block(ui, icon, Align2::LEFT_CENTER, vec2(14.0, 14.0));
    ghost.block(
        ui,
        pos2(left + 24.0, upper),
        Align2::LEFT_CENTER,
        vec2(title, 8.0),
    );
    ghost.block(
        ui,
        pos2(left + 24.0, lower),
        Align2::LEFT_CENTER,
        vec2(sub, 6.0),
    );
    ghost.block(
        ui,
        pos2(right, upper),
        Align2::RIGHT_CENTER,
        vec2(34.0, 7.0),
    );
    ghost.block(
        ui,
        pos2(right, lower),
        Align2::RIGHT_CENTER,
        vec2(24.0, 6.0),
    );
}

fn ranked<'a>(
    report: &'a WorkReport,
    live: &[HomeSession],
    now: DateTime<Utc>,
    running_only: bool,
    limit: usize,
) -> (Vec<(&'a crate::usage::WorkSessionRow, State)>, usize) {
    let live: BTreeMap<_, _> = live
        .iter()
        .map(|row| ((row.key.0, row.key.1.as_str()), row.state(now)))
        .collect();
    let mut rows: Vec<_> = report
        .sessions
        .iter()
        .filter_map(|row| {
            let session = &row.session;
            let state = live
                .get(&(session.tool, session.id.as_str()))
                .copied()
                .unwrap_or(State::Idle);
            (!running_only || state != State::Idle).then_some((row, state))
        })
        .collect();
    let count = rows.len();
    let sort = |(row, state): &(&crate::usage::WorkSessionRow, State)| {
        let state = match state {
            State::Running => 0,
            State::Waiting => 1,
            State::Idle => 2,
        };
        (
            state,
            Reverse(row.session.last_active_ms),
            Reverse(row.session.total()),
        )
    };
    let compare = |a: &_, b: &_| {
        sort(a)
            .cmp(&sort(b))
            .then_with(|| a.0.title.cmp(&b.0.title))
            .then_with(|| {
                (a.0.session.tool, &a.0.session.id).cmp(&(b.0.session.tool, &b.0.session.id))
            })
    };
    if rows.len() > limit {
        rows.select_nth_unstable_by(limit, compare);
        rows.truncate(limit);
    }
    rows.sort_unstable_by(compare);
    (rows, count)
}

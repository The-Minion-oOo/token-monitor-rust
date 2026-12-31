//! What the Dashboard's drawer says about a session, group, workspace, tool, model or device.

use super::appearance::Palette;
use super::dashboard_attribution::{self as attribution, share_text};
use super::dashboard_drawer::{self as drawer, BarRow, DRAWER_COLUMNS, Drawer, Head, Mark};
use super::dashboard_ribbon::{cache_hit, composition};
use super::dashboard_work::{Data, Rows, badge, cost_text, entry_title};
use super::device_work::{Device, device_mark};
use super::sessions::{RowLive, model_text};
use super::{currency, detail_tokens, model_settings, session_settings};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{self, rows, scaled};
use crate::device_kind::Kind;
use crate::projects::Project;
use crate::session_activity::Setup;
use crate::session_history::GroupKind;
use crate::usage::{SessionCost, Tokens, Tool, WorkEntry, WorkReport, dashboard_token_parts};
use chrono::{DateTime, Local};
use eframe::egui::{self, Align2, RichText, Ui, pos2, vec2};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;

const LINKED_ROWS: usize = 8;
const RELATED_SESSIONS: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Item {
    Session(SessionKey),
    /// A group identified by one of its sessions.
    Group(GroupKind, SessionKey),
    Workspace(Option<String>),
    Tool(Tool),
    Model(String),
    Device,
    ScopedDevice(Option<String>),
    /// Shows only this device, and opens nothing.
    OnlyDevice(Option<String>),
    /// The same for all of them.
    EveryDevice,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SessionKey {
    tool: Tool,
    id: String,
    owner: Option<Arc<str>>,
}

impl SessionKey {
    fn of(row: &crate::usage::WorkSessionRow) -> Self {
        Self {
            tool: row.session.tool,
            id: row.session.id.clone(),
            owner: row.owner.clone(),
        }
    }

    fn matches(&self, row: &crate::usage::WorkSessionRow) -> bool {
        self.tool == row.session.tool && self.id == row.session.id && self.owner == row.owner
    }
}

impl Item {
    pub(super) fn session(row: &crate::usage::WorkSessionRow) -> Self {
        Self::Session(SessionKey::of(row))
    }

    pub(super) fn entry(report: &WorkReport, entry: &WorkEntry) -> Self {
        let session = SessionKey::of(&report.sessions[entry.members[0]]);
        match entry.kind {
            Some(kind) => Self::Group(kind, session),
            None => Self::Session(session),
        }
    }
}

enum Page<'a> {
    Session(&'a WorkReport, usize),
    Group(&'a WorkReport, &'a WorkEntry),
    Workspace(&'a WorkReport, &'a Project),
    Attribution(&'a attribution::Frame, &'a attribution::Row),
    Device,
    ScopedDevice(&'a Device),
}

impl<'a> Page<'a> {
    /// The item as the latest reports have it.
    fn find(item: &Item, data: &Data<'a>) -> Option<Self> {
        let report = data.report.map(Arc::as_ref);
        let key = match item {
            Item::Session(session) => {
                let report = report?;
                let position = report
                    .sessions
                    .iter()
                    .position(|row| session.matches(row))?;
                return Some(Self::Session(report, position));
            }
            Item::Group(kind, session) => {
                let report = report?;
                let entry = report.entries.iter().find(|entry| {
                    entry.kind == Some(*kind)
                        && entry
                            .members
                            .iter()
                            .any(|&member| session.matches(&report.sessions[member]))
                });
                return Some(Self::Group(report, entry?));
            }
            Item::Workspace(key) => {
                let report = report?;
                let mut rows = report.projects.rows.iter();
                let project = rows.find(|project| project.key == *key)?;
                return Some(Self::Workspace(report, project));
            }
            Item::Device => return Some(Self::Device),
            Item::OnlyDevice(_) | Item::EveryDevice => return None,
            Item::ScopedDevice(id) => {
                let device = data.devices?.iter().find(|device| {
                    device.name.as_ref().map(|(id, _)| id.as_str()) == id.as_deref()
                })?;
                return Some(Self::ScopedDevice(device));
            }
            Item::Tool(tool) => attribution::Key::Tool(*tool),
            Item::Model(model) => attribution::Key::Model(model.clone()),
        };
        let frame = data.attribution?;
        Some(Self::Attribution(frame, frame.row(&key)?))
    }
}

enum Next {
    Open(Item),
    /// Opens a session of the group on show.
    Member(Item),
    Back,
}

/// The entries that used an item of a report, with their tokens.
type Related = (Arc<WorkReport>, Item, Vec<(usize, u64)>);

#[derive(Default)]
pub(super) struct View {
    item: Option<Item>,
    /// The group that led to this session, and how far it was scrolled.
    back: Option<(Item, f32)>,
    by_model: bool,
    drawer: Drawer,
    related: Option<Related>,
}

impl View {
    pub(super) fn open(&mut self, item: Item, opener: egui::Id) {
        self.clear();
        self.item = Some(item);
        self.drawer.open(opener);
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn draw(&mut self, ui: &Ui, data: &Data<'_>, rows: &Rows) {
        let shown = self.item.as_ref();
        let Some((item, page)) = shown.and_then(|item| Some((item, Page::find(item, data)?)))
        else {
            self.item = None;
            self.drawer.rest(ui);
            return;
        };
        if let (Page::Attribution(..), Some(report)) = (&page, data.report) {
            let known = |(old, old_item, _): &Related| Arc::ptr_eq(old, report) && old_item == item;
            if !self.related.as_ref().is_some_and(known) {
                let found = related_sessions(report, item);
                self.related = Some((Arc::clone(report), item.clone(), found));
            }
        }
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let this_device = super::devices::computer_name();
        let (mark, title, subtitle) = match &page {
            Page::Session(report, position) => {
                let row = &report.sessions[*position];
                let project = row.session.projects.first().map(String::as_str);
                let parts = [
                    Some(row.session.provider_name()),
                    project,
                    data.device_name(row.owner.as_deref()),
                ];
                (
                    Mark::tool(row.session.tool),
                    row.title.as_str(),
                    join(parts.into_iter().flatten()),
                )
            }
            Page::Group(report, entry) => {
                let first = &report.sessions[entry.members[0]].session;
                let tool = (entry.kind != Some(GroupKind::Reviews)).then(|| first.provider_name());
                let badge = badge(language, entry);
                let parts = [
                    tool,
                    report.project(entry),
                    badge.as_deref(),
                    report
                        .entry_device(entry)
                        .and_then(|owner| data.device_name(owner)),
                ];
                (
                    Mark::tool(first.tool),
                    entry_title(language, report, entry),
                    join(parts.into_iter().flatten()),
                )
            }
            Page::Workspace(_, project) => (
                Mark::Workspace,
                project.name.as_str(),
                language.text(Text::DashboardWorkspaces).to_owned(),
            ),
            Page::Attribution(_, row) => {
                let (mark, kind) = match &row.key {
                    attribution::Key::Tool(tool) => (Mark::tool(*tool), Text::DashboardByTool),
                    attribution::Key::Model(model) => (
                        Mark::model(model, palette.model_color(model)),
                        Text::DashboardByModel,
                    ),
                };
                (mark, row.label.as_str(), language.text(kind).to_owned())
            }
            Page::Device => (Mark::Device, this_device, super::system::NAME.to_owned()),
            Page::ScopedDevice(device) => {
                let name = device.name.as_ref().map_or(this_device, |(_, name)| name);
                let stale = device.stale.then(|| language.phrase("Stale"));
                let subtitle = join([Some(device.system.as_str()), stale].into_iter().flatten());
                (device_mark(ui, device), name, subtitle)
            }
        };
        let head = Head {
            mark: Some(mark),
            title,
            subtitle: &subtitle,
            tall: false,
            form: false,
            sheet: false,
            below: false,
        };
        let back = self
            .back
            .as_ref()
            .and_then(|(group, _)| match Page::find(group, data)? {
                Page::Group(report, entry) => Some(entry_title(language, report, entry)),
                _ => None,
            });
        let related = self.related.as_ref().map_or(&[][..], |(_, _, rows)| rows);
        let by_model = &mut self.by_model;
        let shown = self.drawer.show(ui, head, |ui| match page {
            Page::Session(report, position) => {
                let mut next = None;
                if let Some(back) = back {
                    let back = RichText::new(format!("‹ {back}")).size(scaled(ui, 12.0));
                    next = ui.button(back).clicked().then_some(Next::Back);
                    ui.add_space(14.0);
                }
                session(ui, data, rows, report, position);
                next
            }
            Page::Group(report, entry) => group(ui, data, rows, report, entry),
            Page::Workspace(report, project) => {
                workspace(ui, data, report, project, by_model);
                None
            }
            Page::Attribution(frame, row) => shared(ui, data, frame, row, related),
            Page::Device => {
                device(ui, data, rows);
                None
            }
            Page::ScopedDevice(device) => {
                scoped_device(ui, data.display, device);
                None
            }
        });
        if shown.closed {
            self.item = None;
            return;
        }
        match shown.contents {
            None => return,
            Some(Next::Open(item)) => {
                self.item = Some(item);
                self.back = None;
                self.drawer.turn_to(0.0);
            }
            Some(Next::Member(item)) => {
                let group = self.item.replace(item);
                self.back = group.map(|group| (group, self.drawer.scroll));
                self.drawer.turn_to(0.0);
            }
            Some(Next::Back) => {
                if let Some((group, scroll)) = self.back.take() {
                    self.item = Some(group);
                    self.drawer.turn_to(scroll);
                }
            }
        }
        ui.ctx().request_repaint();
    }
}

fn join<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

/// The sessions and groups that used a tool or model, the largest share first.
fn related_sessions(report: &WorkReport, item: &Item) -> Vec<(usize, u64)> {
    let amount = |entry: &WorkEntry| {
        let sessions = entry
            .members
            .iter()
            .map(|&row| &report.sessions[row].session);
        match item {
            Item::Tool(tool) => sessions
                .filter(|session| session.tool == *tool)
                .map(|session| session.total())
                .sum(),
            Item::Model(model) => sessions
                .filter_map(|session| session.models.get(model))
                .map(|tokens| tokens.total())
                .sum(),
            _ => 0_u64,
        }
    };
    let entries = report.entries.iter().enumerate();
    let mut found: Vec<_> = entries
        .map(|(position, entry)| (position, amount(entry)))
        .filter(|(_, tokens)| *tokens > 0)
        .collect();
    found.sort_by_key(|&(_, tokens)| Reverse(tokens));
    found.truncate(RELATED_SESSIONS);
    found
}

fn anatomy(ui: &mut Ui, tokens: &Tokens, total: u128) {
    composition(
        ui,
        super::dashboard::token_anatomy(total, dashboard_token_parts(tokens)),
    );
}

/// A cost without any price shows as a dash, which needs no note.
fn partly_priced(cost: &SessionCost) -> bool {
    cost.unpriced > 0 && cost.usd != 0.0
}

/// How full the context of a running session is, and how long its prompt cache lasts.
fn live_facts(
    ui: &Ui,
    data: &Data<'_>,
    rows: &Rows,
    position: usize,
) -> [(Text, Option<String>); 2] {
    let language = desktop_locale::language(ui);
    let item = rows.live(data, position);
    let live = item.map(|item| RowLive::of(item, data.now));
    let context = live.and_then(|live| live.context);
    let cache = live.and_then(|live| live.cache_minutes).map(|minutes| {
        let text = language.text(Text::DashboardCacheLeft);
        text.replace("{minutes}", &minutes.to_string())
    });
    if let Some(wait) = item.and_then(|item| item.changes_after(data.now)) {
        ui.ctx().request_repaint_after(wait);
    }
    let context =
        context.map(|context| format!("{}%", session_settings::context_percent(ui, context)));
    [
        (Text::DashboardContext, context),
        (Text::DashboardPromptCache, cache),
    ]
}

fn session(ui: &mut Ui, data: &Data<'_>, rows: &Rows, report: &WorkReport, position: usize) {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let session = &report.sessions[position].session;
    let facts = live_facts(ui, data, rows, position);
    drawer::summary(
        ui,
        &units.compact_count(session.total().into(), language),
        &cost_text(language, data.display, &session.local_cost),
        partly_priced(&session.local_cost),
        &facts,
    );
    anatomy(ui, &session.tokens, session.total().into());
}

fn group(
    ui: &mut Ui,
    data: &Data<'_>,
    rows: &Rows,
    report: &WorkReport,
    entry: &WorkEntry,
) -> Option<Next> {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let usage = report.usage(entry);
    let total = report.tokens(entry);
    // The first session of the group started the others.
    let main = (entry.kind == Some(GroupKind::Subagents)).then_some(entry.members[0]);
    let facts = main.map(|main| live_facts(ui, data, rows, main));
    drawer::summary(
        ui,
        &units.compact_count(total.into(), language),
        &cost_text(language, data.display, &usage.local_cost),
        partly_priced(&usage.local_cost),
        facts.as_ref().map_or(&[], |facts| facts),
    );
    anatomy(ui, &usage.tokens, total.into());

    // Long names wrap, so the text on the left decides the height of a row and is made for all of
    // them. The rest is made for the rows in view.
    let seen = |row: usize| {
        let seen = report.sessions[row].session.seen_ms();
        let seen = seen.and_then(DateTime::from_timestamp_millis);
        seen.map(|time| time.with_timezone(&Local))
    };
    let model = |row: usize| {
        let setup = Setup {
            model: report.setups[row].model.clone(),
            effort: None,
        };
        model_text(
            language,
            &report.sessions[row].session,
            &setup,
            data.aliases,
        )
    };
    let first = entry.members[0];
    let alike = |same: &dyn Fn(usize) -> bool| entry.members.iter().all(|&row| same(row));
    let first_day = seen(first).map(|time| time.date_naive());
    let same_day = alike(&|row| seen(row).map(|time| time.date_naive()) == first_day);
    let same_model = alike(&|row| {
        report.setups[row].model == report.setups[first].model
            && (report.sessions[row].session.models.keys())
                .eq(report.sessions[first].session.models.keys())
    });
    let model_heading = if same_model {
        model(first)
    } else {
        String::new()
    };
    let day = |row| seen(row).map_or_else(String::new, |time| language.date(time.date_naive()));
    let project = report.project(entry);

    drawer::section(ui, &model_heading, |ui| {
        if same_day {
            ui.label(
                RichText::new(day(first))
                    .size(scaled(ui, 11.5))
                    .color(palette.secondary),
            );
        }
    });
    let columns = |rect: egui::Rect| {
        let (left, right, width) = (rect.left(), rect.right(), rect.width());
        [left, right - width * 0.24, right]
    };
    ui.add_space(2.0);
    let (_, header) = ui.allocate_space(vec2(ui.available_width(), 25.0));
    let [name_x, tokens_x, cost_x] = columns(header);
    for (x, align, label) in [
        (name_x, Align2::LEFT_TOP, Text::DashboardLastActive),
        (tokens_x, Align2::RIGHT_TOP, Text::DashboardActivityTokens),
        (cost_x, Align2::RIGHT_TOP, Text::DashboardActivityCost),
    ] {
        drawer::text(
            ui,
            pos2(x, header.top()),
            align,
            language.text(label),
            desktop_look::font(ui, 11.5),
            palette.secondary,
            header.width() * 0.5,
        );
    }
    let largest = entry.members.iter();
    let largest = largest.map(|&row| report.sessions[row].session.total());
    let largest = largest.max().unwrap_or(1).max(1) as f32;
    let mut next = None;
    for (index, &member) in entry.members.iter().enumerate() {
        if entry.kind == Some(GroupKind::Subagents) && index == 1 {
            ui.add_space(14.0);
            let count = language.count((entry.members.len() - 1) as u128);
            let heading = format!("{} · {count}", language.text(Text::DashboardSubagent));
            drawer::heading(ui, &heading, |_| ());
        }
        let data_row = &report.sessions[member];
        let session = &data_row.session;
        let own_project = session.projects.first().map(String::as_str);
        let title = Some(data_row.title.as_str()).filter(|title| Some(*title) != own_project);
        let title = title.unwrap_or_default();
        let own_project = own_project.filter(|_| own_project != project);
        let own_day = if same_day { String::new() } else { day(member) };
        let own_model = if same_model {
            String::new()
        } else {
            model(member)
        };
        let details = [
            (!same_day).then_some(own_day.as_str()),
            own_project,
            (!same_model).then_some(own_model.as_str()),
        ];
        let details = join(details.into_iter().flatten());
        let name_width = ui.available_width() * 0.56 - 8.0;
        let lines: Vec<_> = [
            (title, 12.0, palette.text),
            (details.as_str(), 11.0, palette.secondary),
        ]
        .into_iter()
        .filter(|(text, ..)| !text.is_empty())
        .map(|(text, size, color)| {
            let line = drawer::wrapped(ui, text, size, color, name_width);
            let height = (line.size().y + 3.0).max(18.0);
            (line, height, color)
        })
        .collect();
        let height = 26.0 + lines.iter().map(|(_, height, _)| height).sum::<f32>();
        let height = height.max(36.0);
        let id = (
            "drawer-member",
            session.tool.id(),
            &session.id,
            &data_row.owner,
        );
        let open = Next::Member(Item::Session(SessionKey::of(data_row)));
        let place = ui.cursor().with_max_y(ui.cursor().top() + height);
        if !ui.is_rect_visible(place) {
            let row = drawer::click_row(ui, id, height, title);
            if row.gained_focus() {
                row.scroll_to_me(None);
            }
            if row.clicked() {
                next = Some(open);
            }
            continue;
        }
        let tokens = units.compact_count(session.total().into(), language);
        let cost = cost_text(language, data.display, &session.local_cost);
        let time = seen(member);
        let time = time.map_or_else(|| "—".to_owned(), |time| time.format("%H:%M").to_string());
        let name = join([title, &details, &time, &tokens, &cost].into_iter());
        let row = drawer::click_row(ui, id, height, &name);
        if row.clicked() {
            next = Some(open);
        }
        let rect = row.rect.shrink2(drawer::INSET);
        let [name_x, tokens_x, cost_x] = columns(rect);
        ui.painter()
            .hline(rect.x_range(), rect.top(), (1.0, drawer::line(ui)));
        let mut y = rect.top() + 6.0;
        let first = y;
        for (line, height, color) in lines {
            ui.painter().galley(pos2(name_x, y), line, color);
            y += height;
        }
        let small = desktop_look::font(ui, 11.0);
        let time = drawer::text(
            ui,
            pos2(name_x, y),
            Align2::LEFT_TOP,
            &time,
            small.clone(),
            palette.text,
            name_width,
        );
        let track = egui::Rect::from_min_max(
            pos2(time.right() + 12.0, time.center().y - 2.0),
            pos2(name_x + name_width, time.center().y + 2.0),
        );
        let color = palette.tool_color(session.tool);
        drawer::bar(ui, track, session.total() as f32 / largest, color);
        for (x, value, color) in [
            (tokens_x, &tokens, palette.text),
            (cost_x, &cost, palette.secondary),
        ] {
            let font = desktop_look::font(ui, 12.0);
            let width = rect.width() * 0.24 - 4.0;
            drawer::text(
                ui,
                pos2(x, first),
                Align2::RIGHT_TOP,
                value,
                font,
                color,
                width,
            );
        }
    }
    next
}

fn workspace(
    ui: &mut Ui,
    data: &Data<'_>,
    report: &WorkReport,
    project: &Project,
    by_model: &mut bool,
) {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let total = project.tokens.total();
    let all = report.projects.headline.tokens;
    let [input, read, write, _] = dashboard_token_parts(&project.sorted_tokens());
    drawer::summary(
        ui,
        &units.compact_count(total.into(), language),
        &cost_text(language, data.display, &project.cost),
        partly_priced(&project.cost),
        &[
            (
                Text::DashboardTokenShare,
                (all > 0).then(|| share_text(Some(total as f64 / all as f64))),
            ),
            (
                Text::RibbonCacheHit,
                cache_hit(language, input, read, write),
            ),
        ],
    );
    anatomy(ui, &project.sorted_tokens(), total.into());
    if total == 0 {
        return;
    }
    drawer::section(ui, language.text(Text::DashboardBreakdown), |ui| {
        let options = [
            (false, language.text(Text::DashboardByTool)),
            (true, language.text(Text::DashboardByModel)),
        ];
        rows::segments(ui, 10.0, by_model, &options);
    });
    let mut rows: Vec<(u64, &str, egui::Color32)> = if *by_model {
        let mut models = BTreeMap::<&str, u64>::new();
        for (model, tokens) in project.models.values().flatten() {
            *models.entry(model).or_default() += tokens.total();
        }
        let rows = models.into_iter().map(|(model, tokens)| {
            let color = palette.model_color(model);
            let label = model_settings::label(data.aliases, model);
            (tokens, label, color)
        });
        rows.collect()
    } else {
        let tools = project.tools.iter();
        let rows = tools.map(|(&tool, tokens)| {
            let color = palette.tool_color(tool);
            (tokens.total(), tool.name(), color)
        });
        rows.collect()
    };
    rows.retain(|(tokens, ..)| *tokens > 0);
    rows.sort_by_key(|&(tokens, ..)| Reverse(tokens));
    // What the logs didn't name comes last.
    let known = rows.iter().map(|(tokens, ..)| tokens).sum();
    let rest = total.saturating_sub(known);
    if rest > 0 {
        let name = if *by_model {
            "Unknown model"
        } else {
            "Unknown tool"
        };
        rows.push((rest, language.phrase(name), palette.secondary));
    }
    let row = |ui: &mut Ui, tokens: u64, mark, label, color| {
        let share = tokens as f64 / total as f64;
        BarRow {
            mark,
            label,
            note: "",
            fraction: share as f32,
            color,
            value: &units.compact_count(tokens.into(), language),
            share: &share_text(Some(share)),
            columns: DRAWER_COLUMNS,
        }
        .label(ui, drawer::BAR_ROW);
    };
    for (tokens, label, color) in rows {
        row(ui, tokens, Mark::Swatch(color), label, color);
    }
    drawer::section(ui, language.text(Text::DashboardDevices), |_| ());
    let devices = data.devices.unwrap_or_default().iter();
    let known: BTreeMap<_, _> = devices
        .filter_map(|device| Some((&device.name.as_ref()?.0, device)))
        .collect();
    let mut used: Vec<_> = (project.devices.iter())
        .map(|(id, &tokens)| {
            let device = known.get(id);
            let name = device.and_then(|device| device.name.as_ref());
            let mark = device.map_or(Mark::Peer(Kind::Computer), |device| device_mark(ui, device));
            (tokens, name.map_or(id.as_str(), |(_, name)| name), mark)
        })
        .collect();
    let here = total.saturating_sub(project.devices.values().sum());
    used.push((here, super::devices::computer_name(), Mark::Device));
    used.retain(|(tokens, ..)| *tokens > 0);
    used.sort_by_key(|&(tokens, ..)| Reverse(tokens));
    for (tokens, device, mark) in used {
        row(ui, tokens, mark, device, palette.text);
    }
}

/// A tool or a model over the whole range.
fn shared(
    ui: &mut Ui,
    data: &Data<'_>,
    frame: &attribution::Frame,
    row: &attribution::Row,
    related: &[(usize, u64)],
) -> Option<Next> {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    let usage = row.usage;
    let parts = super::dashboard::token_anatomy(usage.tokens, usage.parts);
    let [input, read, write, _, unclassified] = parts;
    let cost = usage.known_cost();
    drawer::summary(
        ui,
        &units.compact_count(usage.tokens, language),
        &cost.map_or_else(
            || "—".to_owned(),
            |cost| data.display.dashboard_cost(language, cost),
        ),
        usage.unpriced > 0 && cost.is_some(),
        &[
            (Text::DashboardTokenShare, Some(frame.token_share(usage))),
            (
                Text::RibbonCacheHit,
                cache_hit(language, input, read, write).filter(|_| unclassified == 0),
            ),
        ],
    );
    composition(ui, parts);
    let mut next = None;
    let linked = frame.linked(row);
    if !linked.is_empty() && usage.tokens > 0 {
        let heading = match row.key {
            attribution::Key::Tool(_) => Text::DashboardByModel,
            attribution::Key::Model(_) => Text::DashboardByTool,
        };
        drawer::section(ui, language.text(heading), |_| ());
        for other in linked.iter().take(LINKED_ROWS) {
            let color = other.color(palette);
            let share = other.usage.tokens as f64 / usage.tokens as f64;
            let bar = BarRow {
                mark: Mark::Swatch(color),
                label: &other.label,
                note: "",
                fraction: share as f32,
                color,
                value: &units.compact_count(other.usage.tokens, language),
                share: &share_text(Some(share)),
                columns: DRAWER_COLUMNS,
            };
            if bar
                .button(ui, ("drawer-linked", other.key.id()), drawer::BAR_ROW)
                .clicked()
            {
                next = Some(Next::Open(other.key.item()));
            }
        }
    }
    if let Some(report) = data.report.filter(|_| !related.is_empty()) {
        let heading = language.text(Text::DashboardRelatedSessions);
        drawer::section(ui, heading, |_| ());
        for (index, &(entry, tokens)) in related.iter().enumerate() {
            let entry = &report.entries[entry];
            let title = entry_title(language, report, entry);
            let tokens = units.compact_count(tokens.into(), language);
            let session = &report.sessions[entry.members[0]].session;
            let id = ("drawer-related", session.tool.id(), &session.id);
            let button = drawer::click_row(ui, id, 31.0, &format!("{title} · {tokens}"));
            if button.clicked() {
                next = Some(Next::Open(Item::entry(report, entry)));
            }
            let rect = button.rect.shrink2(drawer::INSET);
            if index > 0 {
                ui.painter()
                    .hline(rect.x_range(), rect.top(), (1.0, drawer::line(ui)));
            }
            let font = desktop_look::font(ui, 12.0);
            let value = drawer::text(
                ui,
                rect.right_center(),
                Align2::RIGHT_CENTER,
                &tokens,
                font.clone(),
                palette.text,
                90.0,
            );
            drawer::text(
                ui,
                rect.left_center(),
                Align2::LEFT_CENTER,
                title,
                font,
                palette.text,
                value.left() - rect.left() - 14.0,
            );
        }
    }
    next
}

fn device(ui: &mut Ui, data: &Data<'_>, rows: &Rows) {
    let language = desktop_locale::language(ui);
    let report = data.report;
    let sessions = report.map(|report| language.count(report.conversation_count() as u128));
    let activity = data.rate_text(ui).map_or_else(
        || {
            let active = report.map(|_| language.count(rows.active as u128));
            (Text::DashboardWorkRunning, active)
        },
        |rate| (Text::DashboardLiveRate, Some(rate)),
    );
    device_totals(
        ui,
        data.display,
        data.total(),
        data.range_cost,
        data.parts,
        &[(Text::Sessions, sessions), activity],
    );
    let tools = data.attribution.map_or(&[][..], |frame| &frame.tools);
    let tools = tools
        .iter()
        .filter_map(|row| Some((row.tool?, row.usage.tokens)));
    device_tools(ui, data.total(), tools);
}

fn scoped_device(ui: &mut Ui, display: currency::Display, device: &Device) {
    let usage = &device.usage;
    let rate = device
        .live_rate(std::time::Instant::now())
        .map(|rate| format!("{} tok/s", super::token_rate::amount(ui, rate)));
    device_totals(
        ui,
        display,
        usage.tokens,
        usage.price,
        usage.parts,
        &[(Text::DashboardLiveRate, rate)],
    );
    if let Some(tokens) = usage.tools {
        let tools = Tool::ALL
            .into_iter()
            .map(|tool| (tool, tokens[tool.index()]));
        device_tools(ui, usage.tokens, tools);
    }
}

fn device_totals(
    ui: &mut Ui,
    display: currency::Display,
    total: Option<u128>,
    price: Option<(f64, u128, u128)>,
    parts: Option<[u128; 5]>,
    facts: &[(Text, Option<String>)],
) {
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let tokens = total.map(|total| units.compact_count(total, language));
    let known = price.filter(|&(usd, tokens, unpriced)| {
        crate::scanner_report::known_cost(usd, tokens, unpriced)
    });
    let cost = known.map(|(usd, _, unpriced)| {
        let amount = display.dashboard_cost(language, usd);
        if unpriced == 0 {
            amount
        } else {
            format!("{amount} + ?")
        }
    });
    let partial = known.is_some_and(|(_, _, unpriced)| unpriced > 0);
    drawer::summary(
        ui,
        tokens.as_deref().unwrap_or("—"),
        cost.as_deref().unwrap_or("—"),
        partial,
        facts,
    );
    if let Some(parts) = parts {
        composition(ui, parts);
    }
}

fn device_tools(ui: &mut Ui, total: Option<u128>, tools: impl Iterator<Item = (Tool, u128)>) {
    let Some(total) = total.filter(|&total| total > 0) else {
        return;
    };
    let mut tools: Vec<_> = tools.filter(|&(_, tokens)| tokens > 0).collect();
    if tools.is_empty() {
        return;
    }
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let palette = Palette::workspace(ui);
    tools.sort_by_key(|&(_, tokens)| Reverse(tokens));
    drawer::section(ui, language.text(Text::DashboardByTool), |_| ());
    for (tool, tokens) in tools {
        let share = tokens as f64 / total as f64;
        let color = palette.tool_color(tool);
        BarRow {
            mark: Mark::Swatch(color),
            label: tool.name(),
            note: "",
            fraction: share as f32,
            color,
            value: &units.compact_count(tokens, language),
            share: &share_text(Some(share)),
            columns: DRAWER_COLUMNS,
        }
        .label(ui, drawer::BAR_ROW);
    }
}

#[cfg(test)]
mod tests {
    use super::super::appearance::text_that_does_not_fit;
    use super::super::dashboard_window::DeviceUsage;
    use super::super::dashboard_work;
    use super::*;
    use crate::scanner_report::ModelUsage;
    use crate::session_activity::{Context, Live, State};
    use crate::usage::dashboard_work_fixture::{NOW_MS, report};
    use crate::usage::{HomeSession, ModelReport};
    use egui::accesskit::{Action, ActionRequest, NodeId, Role, TreeId, TreeUpdate};
    use std::time::Duration;

    /// The two lower panels and their drawer without a window.
    struct Page {
        ctx: egui::Context,
        work: dashboard_work::View,
        attribution: attribution::View,
        details: View,
        report: Option<Arc<WorkReport>>,
        devices: Option<Vec<Device>>,
        frame: attribution::Frame,
        live: Arc<[HomeSession]>,
        display: super::super::currency::Display,
        repaint: Duration,
        painted: Vec<String>,
        /// The texts that did not fit, and those over several lines.
        cut: Vec<String>,
        wrapped: Vec<String>,
    }

    /// What the scan says about each model over the same range.
    fn model_report(report: &WorkReport) -> ModelReport {
        let mut models = ModelReport {
            unsorted: Default::default(),
            day: report.projects.day,
            tools: BTreeMap::new(),
            models: BTreeMap::new(),
            timing: None,
        };
        let add = |usage: &mut ModelUsage, tokens: Tokens, cost: f64| {
            usage.tokens.add(tokens).unwrap();
            usage.cost_usd += cost;
        };
        for project in &report.projects.rows {
            for (&tool, tokens) in &project.tools {
                add(models.tools.entry(tool).or_default(), *tokens, 0.5);
            }
            for (&tool, rows) in &project.models {
                for (model, tokens) in rows {
                    let models = models.models.entry(tool).or_default();
                    add(models.entry(model.clone()).or_default(), *tokens, 0.5);
                }
            }
        }
        models
    }

    impl Page {
        fn new(report: Arc<WorkReport>) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            let models = model_report(&report);
            let frame = attribution::Frame::new(
                Some(report.projects.totals),
                Some(&models),
                &Default::default(),
            );
            Self {
                ctx,
                work: Default::default(),
                attribution: Default::default(),
                details: View::default(),
                report: Some(report),
                devices: None,
                frame,
                live: Arc::default(),
                display: super::super::currency::Settings::open(folder.path()).display(),
                repaint: Duration::MAX,
                painted: Vec::new(),
                cut: Vec::new(),
                wrapped: Vec::new(),
            }
        }

        fn show(&mut self, ui: &mut egui::Ui, panels: bool) {
            let aliases = Default::default();
            let report = self.report.clone();
            let live = Arc::clone(&self.live);
            let totals = report.as_ref().map(|report| report.projects.totals);
            let data = Data {
                report: report.as_ref(),
                error: false,
                totals,
                range_total: totals.map(|counts| counts.into_iter().sum()),
                range_cost: Some((1.28, 4_650, 550)),
                parts: None,
                attribution: Some(&self.frame),
                live: &live,
                current: true,
                rate: Some(41.6),
                aliases: &aliases,
                devices: self.devices.as_deref(),
                display: self.display,
                now: DateTime::from_timestamp_millis(NOW_MS).unwrap(),
            };
            self.work.rows.update(&data, ui.ctx());
            if panels {
                let work = self.work.draw(ui, &data);
                let counts = report.as_ref().map(|report| &report.conversations);
                let shared = self.attribution.draw(ui, &self.frame, counts, self.display);
                if let Some((item, opener)) = work.or(shared) {
                    self.details.open(item, opener);
                }
            }
            self.details.draw(ui, &data, &self.work.rows);
        }

        fn draw(&mut self, events: Vec<egui::Event>) -> TreeUpdate {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(700.0, 1_600.0),
                )),
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let mut output = ctx.run_ui(input, |ui| self.show(ui, true));
            self.repaint = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            let texts = |wanted: fn(&egui::Galley) -> bool| -> Vec<_> {
                let galleys = output.shapes.iter().filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(&text.galley),
                    _ => None,
                });
                let wanted = galleys.filter(|galley| wanted(galley));
                wanted.map(|galley| galley.text().to_owned()).collect()
            };
            self.painted = texts(|_| true);
            self.cut = texts(|galley| galley.elided);
            self.wrapped = texts(|galley| galley.rows.len() > 1);
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        }

        fn click(&mut self, label: &str) -> TreeUpdate {
            let update = self.draw(Vec::new());
            let target_node = node(&update, label);
            self.draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })]);
            self.draw(Vec::new())
        }

        fn escape(&mut self) -> TreeUpdate {
            self.draw(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
            self.draw(Vec::new())
        }

        fn shows(&self, text: &str) -> bool {
            self.painted.iter().any(|painted| painted == text)
        }
    }

    fn labels(update: &TreeUpdate, role: Role) -> Vec<(NodeId, &str)> {
        let nodes = update.nodes.iter();
        nodes
            .filter(|(_, node)| node.role() == role)
            .filter_map(|(id, node)| Some((*id, node.label().or(node.value())?)))
            .collect()
    }

    fn node(update: &TreeUpdate, label: &str) -> NodeId {
        let buttons = labels(update, Role::Button);
        let found = buttons.iter().find(|(_, text)| text.starts_with(label));
        found
            .unwrap_or_else(|| panic!("Missing {label:?} in {buttons:?}"))
            .0
    }

    #[test]
    fn larger_text_fits_the_lower_panels_and_the_drawer() {
        let mut page = Page::new(report());
        for open in [false, true] {
            if open {
                page.click("Ship the basket page");
            }
            let size = vec2(700.0, 1_600.0);
            let (fixed, overlaps) = text_that_does_not_fit(size, |ui| page.show(ui, !open));
            assert!(fixed.is_empty(), "{open}: {fixed:?}");
            assert!(overlaps.is_empty(), "{open}: {overlaps:#?}");
        }
    }

    #[test]
    fn a_group_opens_in_the_drawer_and_its_sessions_lead_back() {
        let mut page = Page::new(report());
        let first = page.draw(Vec::new());
        let row = node(
            &first,
            "Ship the basket page · shop · gpt-5.4-codex · 1 subagents · 3K · $0.75",
        );
        let opened = page.click("Ship the basket page");
        assert_eq!(opened.focus, node(&opened, "Close"));
        assert!(page.shows("Codex · shop · 1 subagents · TEST-PC"));
        let parts = labels(&opened, Role::Label);
        for part in ["Cache read · 1.8K · 60.0%", "Output · 300 · 10.0%"] {
            assert!(parts.iter().any(|(_, label)| *label == part), "{parts:?}");
        }

        let member = page.click("Check the totals · ");
        assert!(page.shows("Codex · shop · TEST-PC"));
        assert_eq!(member.focus, node(&member, "Close"));
        let back = page.click("‹ Ship the basket page");
        assert!(page.shows("Codex · shop · 1 subagents · TEST-PC"));
        assert_eq!(back.focus, node(&back, "Close"));

        assert_eq!(page.escape().focus, row);
        page.draw(Vec::new());
        assert_eq!(page.draw(Vec::new()).focus, row);
        assert_eq!(page.repaint, Duration::MAX);
        assert!(!page.shows("Codex · shop · 1 subagents · TEST-PC"));
    }

    fn peer(id: &str, name: &str, system: &str, usage: DeviceUsage) -> Device {
        Device {
            name: Some((id.to_owned(), name.to_owned())),
            kind: Kind::Desktop,
            system: system.to_owned(),
            stale: false,
            observed_at: None,
            usage,
            rate: None,
            work: Default::default(),
        }
    }

    #[test]
    fn device_heading_counts_rows_without_a_session_report() {
        let mut page = Page::new(report());
        page.report = None;
        page.devices = Some(vec![
            peer("linux", "Workstation", "Linux", DeviceUsage::default()),
            peer("windows", "Workstation", "Windows", DeviceUsage::default()),
            peer("mac", "Workstation", "macOS", DeviceUsage::default()),
        ]);
        page.click("Devices");
        assert!(
            page.painted
                .windows(2)
                .any(|pair| pair == ["Devices", "3/3"]),
            "{:?}",
            page.painted,
        );
    }

    #[test]
    fn device_drawer_uses_only_the_selected_device_across_refreshes() {
        let mut page = Page::new(report());
        let mut tools = crate::usage::empty_tool_counts();
        tools[Tool::Claude.index()] = 430;
        let usage = DeviceUsage::from_local(
            Some(530),
            Some((0.25, 530, 100)),
            Some([500, 0, 0, 30, 0]),
            Some(tools),
        );
        let mut linux = peer("linux-peer", "Workstation", "Linux", usage);
        linux.stale = true;
        let windows = peer(
            "windows-peer",
            "Workstation",
            "Windows",
            DeviceUsage::from_local(Some(810), None, None, None),
        );
        // With several, a click only chooses one, and the row says what it does.
        page.devices = Some(vec![linux.clone(), windows.clone()]);
        page.click("Devices");
        assert!(page.shows("1/2") && page.shows("Linux"));
        page.click("Workstation · Linux · 530 · 40%");
        assert!(!page.shows("Linux · Stale"));
        page.details.item = None;
        page.devices = Some(vec![linux]);
        let list = page.draw(Vec::new());
        let row = node(&list, "Workstation · Linux · 530 · 100%");
        let focused = page.draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: row,
            data: None,
        })]);
        assert_eq!(focused.focus, row);
        page.draw(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]);
        let opened = page.draw(Vec::new());
        assert_eq!(opened.focus, node(&opened, "Close"));
        for text in ["Linux · Stale", "By tool", "430", "$0.25 + ?"] {
            assert!(page.shows(text), "{text}: {:?}", page.painted);
        }
        assert!(!page.shows("42 tok/s"));
        assert!(!page.shows("$1.28 + ?"));
        let linux = &mut page.devices.as_mut().unwrap()[0];
        linux.usage = DeviceUsage::from_local(Some(900), Some((0.50, 900, 0)), None, None);
        page.draw(Vec::new());
        assert!(page.shows("Linux · Stale"));
        assert!(page.shows("$0.50"));
        assert!(!page.shows("$0.25 + ?"));
        assert_eq!(page.escape().focus, row);

        page.devices = Some(vec![windows]);
        page.draw(Vec::new());
        page.click("Workstation · Windows · 810 · 100%");
        assert!(page.shows("Windows"));
        assert!(page.shows("—"));
        assert!(!page.shows("$0.25 + ?"));
        page.devices
            .as_mut()
            .unwrap()
            .retain(|device| device.system != "Windows");
        page.draw(Vec::new());
        assert!(page.details.item.is_none());
    }

    #[test]
    fn shared_session_drawer_keeps_its_owning_device() {
        let mut shared = report();
        let shared_report = Arc::get_mut(&mut shared).unwrap();
        for row in &mut shared_report.sessions {
            row.owner = Some(Arc::from("remote-id"));
        }
        let row = &shared_report.sessions[0];
        let key = SessionKey::of(row);
        let mut local = row.clone();
        local.owner = None;
        assert!(!key.matches(&local));
        let mut page = Page::new(shared);
        page.devices = Some(vec![peer(
            "remote-id",
            "Lab PC",
            "Linux",
            DeviceUsage::default(),
        )]);
        page.click("Ship the basket page");
        assert!(page.shows("Codex · shop · 1 subagents · Lab PC"));
        page.click("Check the totals · ");
        assert!(page.shows("Codex · shop · Lab PC"));
        page.devices.as_mut().unwrap()[0].name.as_mut().unwrap().1 = "Lab Laptop".to_owned();
        page.draw(Vec::new());
        assert!(page.shows("Codex · shop · Lab Laptop"));
        page.devices = Some(Vec::new());
        page.draw(Vec::new());
        assert!(page.shows("Codex · shop"));
        assert!(!page.shows("Codex · shop · TEST-PC"));
    }

    #[test]
    fn long_titles_wrap_in_the_drawer() {
        let mut report = report();
        let title =
            "Check the totals of every aisle and the receipts for the spring order ".repeat(2);
        let title = title.trim_end();
        let sessions = &mut Arc::get_mut(&mut report).unwrap().sessions;
        let row = sessions
            .iter_mut()
            .find(|row| row.title == "Check the totals");
        row.unwrap().title = title.to_owned();
        let mut page = Page::new(report);
        let opened = page.click("Ship the basket page");
        let bounds = |label: &str| {
            let id = node(&opened, label);
            let (_, node) = opened.nodes.iter().find(|(other, _)| *other == id).unwrap();
            node.bounds().unwrap()
        };
        assert!(bounds(title).height() > 80.0);
        assert!(page.wrapped.iter().any(|text| text == title));
        assert!(!page.cut.iter().any(|text| text == title));
        // Its own page has it as the title.
        page.click(title);
        assert!(page.shows("Codex · shop · TEST-PC"));
        assert!(page.wrapped.iter().any(|text| text == title));
    }

    #[test]
    fn a_tool_links_to_its_models_and_sessions_until_the_item_is_gone() {
        let mut page = Page::new(report());
        page.click("Codex · 1 session · 3.1K · 66.7%");
        assert!(page.shows("By tool"));
        assert!(page.shows("Related sessions"));
        let model = page.click("gpt-5.4-codex · 3.1K · 100.0%");
        // The bars of the page behind keep their names, so the drawer's own comes last.
        assert_eq!(model.focus, node(&model, "Close"));
        assert!(page.shows("By model"));
        page.click("Codex Auto Review · 100");
        assert!(page.shows("2 background runs · TEST-PC"));

        page.report = None;
        page.draw(Vec::new());
        let gone = page.draw(Vec::new());
        assert_eq!(gone.focus, node(&gone, "Codex · 3.1K · 66.7%"));
        assert!(!page.shows("2 background runs · TEST-PC"));
    }

    #[test]
    fn an_open_drawer_asks_for_no_frames() {
        let mut page = Page::new(report());
        for (list, row) in [
            ("All", "Ship the basket page"),
            ("All", "docs · "),
            ("All", "Codex · 1 session"),
            ("Workspaces", "shop · "),
            ("Devices", "TEST-PC · 42"),
        ] {
            page.click(list);
            page.click(row);
            for _ in 0..20 {
                page.draw(Vec::new());
            }
            assert_eq!(page.repaint, Duration::MAX, "{row}");
            page.escape();
        }
    }

    #[test]
    fn partly_priced_drawers_say_so() {
        for unpriced in [0, 5] {
            let mut report = report();
            let priced = Arc::get_mut(&mut report).unwrap();
            for row in &mut priced.sessions {
                row.session.local_cost.unpriced = unpriced;
            }
            for project in &mut Arc::get_mut(&mut priced.projects).unwrap().rows {
                project.cost.unpriced = unpriced;
            }
            let mut page = Page::new(report);
            for (list, row) in [("All", "docs · "), ("Workspaces", "shop · ")] {
                page.click(list);
                page.click(row);
                assert_eq!(page.shows("Partial pricing"), unpriced > 0, "{row}");
                page.escape();
            }
            page.click("Devices");
            page.click("TEST-PC · 42");
            assert!(page.shows("Partial pricing"));
        }
    }

    #[test]
    fn workspaces_and_the_device_share_the_drawer() {
        let mut page = Page::new(report());
        page.click("Workspaces");
        page.click("shop · Codex 75%, Claude 25% · 4K · $1.16");
        // 4,040 of 4,650 tokens.
        assert!(page.shows("86.9%"));
        assert!(page.shows("69%"));
        let device = page.painted.iter().rposition(|text| text == "TEST-PC");
        assert_eq!(page.painted[device.unwrap() - 1], "Devices");
        page.escape();
        page.click("Devices");
        let system = crate::windows::system::NAME;
        page.click(&format!("TEST-PC · 42 tok/s · {system} · 4.7K · 100%"));
        for text in ["42 tok/s", system, "$1.28 + ?"] {
            assert!(page.shows(text), "{text}");
        }
    }

    #[test]
    fn a_workspace_lists_what_its_logs_did_not_name() {
        let mut report = Arc::into_inner(report()).unwrap();
        let projects = Arc::get_mut(&mut report.projects).unwrap();
        for project in &mut projects.rows {
            project.models.clear();
            project.tools.remove(&Tool::Claude);
        }
        let mut page = Page::new(Arc::new(report));
        page.click("Workspaces");
        page.click("shop · ");
        assert!(page.shows("Unknown tool"), "{:?}", page.painted);
        page.click("By model");
        assert!(page.shows("Unknown model"), "{:?}", page.painted);
        assert!(!page.shows("Unknown tool"));
    }

    #[test]
    fn a_group_shows_the_context_of_the_session_that_started_it() {
        let report = report();
        let mut page = Page::new(report.clone());
        let group = report.entries.iter();
        let mut group = group.filter(|entry| entry.kind == Some(GroupKind::Subagents));
        let main = &report.sessions[group.next().unwrap().members[0]].session;
        let context = Some(Context {
            tokens: 74,
            window: 200,
        });
        let state = Live {
            state: State::Waiting,
            context,
            ..Default::default()
        };
        let mut live = HomeSession::fixture(main, Default::default(), state);
        live.last_active_ms = Some(NOW_MS - 60_000);
        page.live = Arc::new([live]);
        page.click("Ship the basket page");
        let context = page.painted.iter().position(|text| text == "Context");
        assert_eq!(page.painted[context.unwrap() + 1], "37%");
    }

    #[test]
    fn rows_are_worked_out_once_and_wake_only_for_live_sessions() {
        let report = report();
        let mut page = Page::new(report.clone());
        // egui draws a new window a few times to settle its layout.
        for _ in 0..3 {
            page.draw(Vec::new());
        }
        assert_eq!(page.repaint, Duration::MAX);
        let built = page.work.rows.version;
        page.draw(Vec::new());
        assert_eq!(page.work.rows.version, built);

        let split = report.sessions.iter().find(|row| row.session.id == "split");
        let mut live = HomeSession::fixture(
            &split.unwrap().session,
            Default::default(),
            Live {
                state: State::Waiting,
                context: Some(Context {
                    tokens: 50,
                    window: 200,
                }),
                ..Default::default()
            },
        );
        live.last_active_ms = Some(NOW_MS - 60_000);
        page.live = Arc::new([live]);
        let update = page.draw(Vec::new());
        node(
            &update,
            "docs · Waiting for you · docs · 2 models · 25% · 1.6K · $0.50",
        );
        assert!(page.shows("1 active"));
        let changed = page.work.rows.version;
        assert_ne!(changed, built);
        assert!(page.repaint < Duration::MAX);
        page.draw(Vec::new());
        assert_eq!(page.work.rows.version, changed);
    }

    #[test]
    fn empty_lists_say_why_beside_silent_ghosts() {
        let empty = crate::projects::ProjectReport::new(
            report().projects.day,
            crate::projects::ProjectRange::Today,
            Vec::new(),
            crate::usage::empty_tool_counts(),
        );
        let empty = WorkReport::new(empty, Vec::new(), Default::default(), false);
        let mut page = Page::new(Arc::new(empty));
        for (mode, reason) in [
            ("All", "No sessions in this scope"),
            ("Running", "No active sessions right now"),
            ("Workspaces", "No workspaces in this scope"),
        ] {
            let update = page.click(mode);
            assert!(page.shows(reason), "{reason}");
            assert!(page.shows("No usage history yet"));
            let buttons = labels(&update, Role::Button);
            assert!(buttons.iter().all(|(_, label)| !label.contains('·')));
        }
    }
}

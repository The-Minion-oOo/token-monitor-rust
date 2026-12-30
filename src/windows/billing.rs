//! Saved subscriptions and top-ups: where they are kept, and the places that show and edit them.

use super::appearance::Palette;
use super::billing_calendar::Calendar;
use super::billing_cards::{self as cards, Press};
use super::billing_editor::{CLOSE, Editor, Outcome, Step};
use super::billing_services::Account;
use super::billing_summary::{self as summary, Data, Filter, Key, Overview, Worth};
use super::billing_upcoming as upcoming;
use super::billing_widget::{self as widget, Scope};
use super::dashboard_drawer::{self as drawer, Drawer};
use super::subscriptions::{Binding, Document, Kind, Record, Status, Unreadable};
use super::{
    BenchmarkEvent, billing_history, billing_services as services, currency, dashboard_window,
    data_card, emit_benchmark, limit_settings,
};
use crate::desktop_locale::{self, Language, fill, phrase};
use crate::desktop_look::rows::{self, note};
use crate::desktop_look::{Look, icons};
use crate::hub::subscriptions::stamp;
use crate::profile_json;
use crate::usage::{ModelReport, YearUsage};
use chrono::{Local, NaiveDate, Utc};
use eframe::egui::{self, Context, Ui, ViewportId};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) use super::billing_summary::Frame;

mod settings;
mod shared;
pub(super) use shared::Link;
use shared::{Saved, Shared};

const DAMAGED: &str = "Some saved subscriptions could not be read. The files are unchanged, and nothing can be saved until they can be read.";
const NEWER: &str = "These subscriptions were saved by a newer version. They are unchanged, and this version can't show or edit them.";
const STALE: &str = "This list was changed elsewhere first. It has been reloaded — check it and make your change again.";
const WRITE_FAILED: &str =
    "Could not write to disk, so nothing was saved. Your records are unchanged.";
const UNFIT: &str = "This record can't be saved as it is. Your records are unchanged.";
const GONE: &str = "This record was deleted elsewhere, so changes can no longer be saved.";
const CHANGED: &str =
    "This record was changed elsewhere. Close and reopen it to see the latest version.";
/// Starting a new record, as a way out of an open one.
const ADD: &str = "add";
/// The page is laid out in two columns from this width.
const WIDE: f32 = 857.0;
/// The width of the calendar beside the figures.
const SIDE: f32 = 340.0;
/// The height of the buttons under the editor in the drawer.
const FOOTER: f32 = 55.0;

#[derive(Default)]
pub(super) struct DashboardView {
    list: cards::View,
    pub(super) calendar: Calendar,
    pub(super) history: billing_history::View,
    panel: Panel,
    reported: Option<Report>,
}

/// The drawer with the editor in it.
#[derive(Default)]
struct Panel {
    drawer: Drawer,
    /// What it shows: the step of the editor and the record it is about.
    drawn: Option<(Step, Option<String>)>,
}

/// What a replay checks.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Report {
    records: Vec<RecordReport>,
    services: Vec<ServiceReport>,
    monthly_usd: f64,
    paid_this_year_usd: f64,
    paid_usd: f64,
    month_worth: Option<Worth>,
    year_worth: Option<Worth>,
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
struct RecordReport {
    id: String,
    service: String,
    account: String,
    status: Status,
    price: String,
    next_renewal: Option<NaiveDate>,
    ends: Option<NaiveDate>,
    topped_up: u64,
    topped_up_this_month: u64,
    balance: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
struct ServiceReport {
    service: String,
    monthly_usd: f64,
    usage: Option<summary::Cost>,
}

pub(super) struct Billing {
    directory: PathBuf,
    document: Document,
    shared: Shared,
    /// The Hub that has no yes to share the list.
    unshared: Option<String>,
    /// Why the saved list can't be changed.
    problem: Option<&'static str>,
    /// The last change that failed outside the editor.
    message: Option<&'static str>,
    /// Moves on with every change to the records or accounts.
    revision: u64,
    accounts: Vec<Account>,
    /// What `accounts` is put together from.
    codex_account: Option<String>,
    limit_accounts: Vec<Account>,
    overview: Option<(Key, Overview)>,
    /// The year's costs, with the records, day and usage they were added up from.
    year: Option<((u64, NaiveDate, u64), summary::ServiceCosts)>,
    editor: Option<Editor>,
    /// The window the editor is open in.
    owner: Option<ViewportId>,
    /// Settings lists the plans that ended too.
    settings_ended: bool,
    /// The editor of the main window, over the page that opened it.
    sheet: Panel,
    /// The Subscriptions page and the Top-ups page of the main window.
    widget: widget::View,
    top_ups: cards::View,
    replay_day: Option<NaiveDate>,
    replay_pending: bool,
}

/// Whether there is no such file. Another file in the place of a folder counts as that too.
fn is_missing(path: &Path) -> bool {
    match path.try_exists() {
        Ok(found) => !found,
        Err(error) => error.kind() == std::io::ErrorKind::NotADirectory,
    }
}

/// Reads the saved list. Until it is first saved, that is the two older files.
fn read(directory: &Path) -> (Document, Option<&'static str>) {
    let path = directory.join("billing.json");
    match profile_json::read::<Value>(&path) {
        Ok(Value::Null) if is_missing(&path) => {
            let (document, complete) = Document::import(directory);
            (document, (!complete).then_some(DAMAGED))
        }
        Ok(value) => match Document::parse(value) {
            Ok(document) => (document, None),
            Err(Unreadable::Newer) => (Document::default(), Some(NEWER)),
            Err(Unreadable::Damaged) => (Document::default(), Some(DAMAGED)),
        },
        Err(_) => (Document::default(), Some(DAMAGED)),
    }
}

/// Writes a list and reads it back. If that fails, the file is put back as it was, so the older
/// files are never replaced by one that can't be read. They stay on disk either way.
fn write(directory: &Path, document: &Document) -> Result<(), &'static str> {
    let fits = serde_json::to_value(document)
        .is_ok_and(|value| Document::parse(value).is_ok_and(|read| read == *document));
    if !fits {
        return Err(UNFIT);
    }
    let path = directory.join("billing.json");
    let before: Option<Value> = path
        .exists()
        .then(|| profile_json::read(&path))
        .transpose()
        .map_err(|_| WRITE_FAILED)?;
    profile_json::write(&path, document).map_err(|_| WRITE_FAILED)?;
    if read(directory) == (document.clone(), None) {
        return Ok(());
    }
    let _ = match before {
        Some(before) => profile_json::write(&path, &before),
        None => std::fs::remove_file(&path),
    };
    Err(WRITE_FAILED)
}

impl Billing {
    pub(super) fn open(directory: &Path) -> Self {
        let (document, problem) = read(directory);
        Self {
            directory: directory.into(),
            document,
            shared: Shared::default(),
            unshared: None,
            problem,
            message: None,
            revision: 0,
            accounts: Vec::new(),
            codex_account: None,
            limit_accounts: Vec::new(),
            overview: None,
            year: None,
            editor: None,
            owner: None,
            settings_ended: false,
            sheet: Panel::default(),
            widget: widget::View::default(),
            top_ups: cards::View::filtered(Filter::TopUps),
            replay_day: None,
            replay_pending: false,
        }
    }

    pub(super) fn today(&self) -> NaiveDate {
        self.replay_day.unwrap_or_else(|| Local::now().date_naive())
    }

    fn records(&self) -> &[Record] {
        if self.foreign() {
            return &[];
        }
        &self.document.subscriptions
    }

    fn reload(&mut self) {
        (self.document, self.problem) = read(&self.directory);
        self.message = None;
        self.revision += 1;
    }

    /// Writes a new list, unless the one on disk is no longer the one it was made from.
    /// A Hub that holds the list gets it instead.
    fn save(&mut self, mut records: Vec<Record>) -> Result<Saved, &'static str> {
        self.drop_names(&mut records, false);
        if let Some(problem) = self.problem {
            return Err(problem);
        }
        if let Some(sent) = self.send(&records) {
            return sent;
        }
        let (saved, problem) = read(&self.directory);
        if let Some(problem) = problem {
            self.problem = Some(problem);
            return Err(problem);
        }
        if saved != self.document {
            self.document = saved;
            self.revision += 1;
            return Err(STALE);
        }
        let mut next = saved;
        next.subscriptions = records;
        next.updated_at = stamp(&next.updated_at);
        next.hub.clear();
        write(&self.directory, &next)?;
        self.document = next;
        self.message = None;
        self.revision += 1;
        Ok(Saved::Done)
    }

    fn drop_names(&self, records: &mut [Record], made_here: bool) {
        for record in records {
            super::billing_services::drop_name(record, &self.accounts, made_here);
        }
    }

    /// Where a record is now, if it is still what was shown.
    fn position(&self, shown: &Record) -> Result<usize, &'static str> {
        let index = self
            .records()
            .iter()
            .position(|record| record.id == shown.id)
            .ok_or(GONE)?;
        if self.records()[index] == *shown {
            Ok(index)
        } else {
            Err(CHANGED)
        }
    }

    fn put(
        &mut self,
        shown: Option<&Record>,
        mut record: Record,
        restyled: bool,
    ) -> Result<Saved, &'static str> {
        let place = shown.map(|shown| self.position(shown)).transpose()?;
        record.updated_at = stamp(&record.updated_at);
        let mut records = self.records().to_vec();
        if record.is_custom() {
            let service = record.service_key();
            let mut others = records.iter_mut().filter(|other| {
                other.service_key() == service && shown.is_none_or(|shown| shown.id != other.id)
            });
            if restyled {
                for other in others {
                    other.custom_color.clone_from(&record.custom_color);
                    other.custom_icon.clone_from(&record.custom_icon);
                    other.custom_icon_monochrome = record.custom_icon_monochrome;
                }
            } else if let Some(other) = others.next() {
                // A record joining a service takes on how it looks.
                record.custom_color.clone_from(&other.custom_color);
                record.custom_icon.clone_from(&other.custom_icon);
                record.custom_icon_monochrome = other.custom_icon_monochrome;
            }
        }
        match place {
            Some(index) => records[index] = record,
            None => {
                if record.id.is_empty() {
                    record.id = (Utc::now().timestamp_micros()..)
                        .map(|time| format!("sub_{time:x}"))
                        .find(|id| records.iter().all(|record| record.id != *id))
                        .expect("an unused id");
                }
                records.push(record);
            }
        }
        self.save(records)
    }

    fn delete(&mut self, shown: &Record) -> Result<Saved, &'static str> {
        let index = self.position(shown)?;
        let mut records = self.records().to_vec();
        records.remove(index);
        self.save(records)
    }

    /// Names the account Codex is signed in to, so records can be bound to it.
    pub(super) fn set_codex_account(&mut self, key: Option<&str>) {
        if self.codex_account.as_deref() != key {
            self.codex_account = key.map(Into::into);
            self.join_accounts();
        }
    }

    /// Names the accounts of the tools with limits, so records can be bound to them too.
    pub(super) fn set_limit_accounts(&mut self, accounts: Vec<Account>) {
        if self.limit_accounts != accounts {
            self.limit_accounts = accounts;
            self.join_accounts();
        }
    }

    fn join_accounts(&mut self) {
        let codex = self.codex_account.iter().map(|key| Account {
            service: "codex".into(),
            binding: Binding {
                account_key: key.clone(),
                ..Binding::default()
            },
            ..Account::default()
        });
        let mut accounts: Vec<Account> = codex.collect();
        for account in &self.limit_accounts {
            let known = accounts.iter_mut().find(|known| {
                (&known.service, &known.binding) == (&account.service, &account.binding)
            });
            match known {
                Some(known) => {
                    known.shown = known.shown.take().or(account.shown.clone());
                    known.plan.clone_from(&account.plan);
                    known.own.clone_from(&account.own);
                    known.balance.clone_from(&account.balance);
                    known.only_money = account.only_money;
                }
                None => accounts.push(account.clone()),
            }
        }
        self.accounts = accounts;
        self.revision += 1;
    }

    /// Usage costs for the records, from the reports the Dashboard shows.
    pub(super) fn frame(
        &mut self,
        day: NaiveDate,
        rates: currency::BillingRates,
        month: Option<&ModelReport>,
        year: Option<&YearUsage>,
    ) -> Frame {
        let year = year.map(|usage| {
            let from = (self.revision, day, usage.revision);
            let kept = self.year.filter(|(held, _)| *held == from);
            let costs = kept.map_or_else(
                || summary::year_costs(self.records(), day, usage),
                |(_, costs)| costs,
            );
            self.year = Some((from, costs));
            costs
        });
        Frame {
            day,
            rates,
            month: month.map(summary::month_costs),
            year,
        }
    }

    /// What the subscriptions returned in a year whose usage is in `days`.
    pub(super) fn year_value(
        &self,
        rates: currency::BillingRates,
        year: i32,
        today: NaiveDate,
        days: &[crate::recap::Day],
    ) -> Option<crate::recap::YearValue> {
        let last = today.min(NaiveDate::from_ymd_opt(year, 12, 31)?);
        summary::year_value(self.records(), rates, last, days)
    }

    fn data<'a>(&'a self, held: &'a (Key, Overview)) -> Data<'a> {
        Data {
            records: self.records(),
            accounts: &self.accounts,
            overview: &held.1,
            key: &held.0,
        }
    }

    /// Takes the overview out for drawing, worked out again only when something in it changed.
    fn overview(&mut self, ctx: &Context, frame: Frame) -> (Key, Overview) {
        let today = self.today();
        if frame.day != today && self.replay_day.is_none() {
            // The day changed since this frame was published.
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        let current = frame.day == today;
        let key = Key {
            revision: self.revision,
            today,
            frame: Frame {
                month: frame.month.filter(|_| current),
                year: frame.year.filter(|_| current),
                ..frame
            },
        };
        self.overview
            .take()
            .filter(|(held, _)| *held == key)
            .unwrap_or_else(|| (key, Overview::new(self.records(), &key)))
    }

    /// The Subscriptions tab of the Dashboard window.
    pub(super) fn dashboard(
        &mut self,
        ui: &mut Ui,
        frame: Frame,
        view: &mut DashboardView,
        benchmark: bool,
    ) {
        self.banner(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        let held = self.overview(ui.ctx(), frame);
        let data = self.data(&held);
        let (history, calendar) = (&mut view.history, &mut view.calendar);
        let mut summary = |ui: &mut Ui| {
            data_card(ui, |ui| {
                let press = cards::kpis(ui, data);
                ui.add_space(18.0);
                history.draw(ui, data, benchmark);
                press
            })
        };
        let width = ui.available_width();
        let (press, opened) = if width < WIDE {
            let press = summary(ui);
            ui.add_space(cards::GAP);
            (press, calendar.draw(ui, data, None, benchmark))
        } else {
            let area = ui.available_rect_before_wrap();
            let at = |left: f32, width: f32| {
                let from = area.min + egui::vec2(left, 0.0);
                let rect = egui::Rect::from_min_size(from, egui::vec2(width, area.height()));
                egui::UiBuilder::new().max_rect(rect)
            };
            let main = width - SIDE - cards::GAP;
            let shown = ui.scope_builder(at(0.0, main), summary);
            // The calendar is as tall as the card beside it. Its payments scroll.
            let height = shown.response.rect.height();
            let mut side = ui.new_child(at(main + cards::GAP, SIDE));
            let opened = calendar.draw(&mut side, data, Some(height), benchmark);
            (shown.inner, opened)
        };
        ui.add_space(18.0);
        let press = cards::list(ui, data, &mut view.list)
            .or(press)
            .or(opened.map(Press::Open));
        if benchmark {
            let report = self.report(data);
            if view.reported.as_ref() != Some(&report) {
                emit_benchmark(BenchmarkEvent::Billing {
                    report: report.clone(),
                });
                view.reported = Some(report);
            }
        }
        self.press(ui.ctx(), press, Kind::Subscription);
        let outcome = self.drawer(ui, &held, &mut view.panel, false);
        self.finish(ui.ctx(), outcome);
        self.overview = Some(held);
    }

    /// Lets `read` see the records and what they add up to.
    pub(super) fn with_data<T>(
        &mut self,
        ctx: &Context,
        frame: Option<Frame>,
        read: impl FnOnce(Option<Data<'_>>) -> T,
    ) -> T {
        let Some(frame) = frame else {
            return read(None);
        };
        let held = self.overview(ctx, frame);
        let result = read(Some(self.data(&held)));
        self.overview = Some(held);
        result
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn is_empty(&self) -> bool {
        self.records().is_empty()
    }

    /// The section on Home. Returns true to open the Subscriptions view.
    pub(super) fn home(&mut self, ui: &mut Ui, frame: Frame) -> bool {
        let held = self.overview(ui.ctx(), frame);
        let opened = upcoming::show(ui, self.data(&held));
        self.overview = Some(held);
        opened
    }

    /// What the total of the Subscriptions page counts.
    pub(super) fn scope(&mut self) -> &mut Scope {
        &mut self.widget.scope
    }

    /// The total above the Subscriptions page.
    pub(super) fn hero(&mut self, ui: &mut Ui, frame: Frame) {
        let held = self.overview(ui.ctx(), frame);
        widget::hero(ui, self.data(&held), self.widget.scope);
        self.overview = Some(held);
    }

    /// The Subscriptions page of the main window, or its Top-ups page.
    pub(super) fn page(&mut self, ui: &mut Ui, frame: Frame, kind: Kind) {
        let place = usize::from(kind == Kind::TopUp);
        super::page_scroll()
            .id_salt(("billing-page", place))
            .show(ui, |ui| {
                self.banner(ui);
                let held = self.overview(ui.ctx(), frame);
                ui.spacing_mut().item_spacing.y = 0.0;
                let press = if kind == Kind::Subscription {
                    let mut view = std::mem::take(&mut self.widget);
                    let press = widget::page(ui, self.data(&held), &mut view);
                    self.widget = view;
                    press
                } else {
                    let mut view = std::mem::take(&mut self.top_ups);
                    let data = self.data(&held);
                    let press = cards::kpis(ui, data);
                    ui.add_space(cards::GAP);
                    let press = cards::list(ui, data, &mut view).or(press);
                    self.top_ups = view;
                    press
                };
                self.press(ui.ctx(), press, kind);
                self.sheet(ui, &held);
                if std::mem::take(&mut self.replay_pending) {
                    let report = self.report(self.data(&held));
                    emit_benchmark(BenchmarkEvent::Billing { report });
                }
                self.overview = Some(held);
            });
    }

    /// Says why the list can't be read or was not saved.
    fn banner(&mut self, ui: &mut Ui) {
        if let Some(message) = self.problem.or(self.message) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, phrase(ui, message));
                let reload = phrase(ui, "Reload saved subscriptions");
                if self.problem.is_some() && ui.button(reload).clicked() {
                    self.reload();
                    repaint(ui.ctx());
                }
            });
        }
        self.ask_to_share(ui);
        self.ask_about_set_aside(ui);
        if self
            .owner
            .is_some_and(|owner| owner != ui.ctx().viewport_id())
        {
            note(ui, "An edit is open in the other window.");
        }
    }

    /// Whether this window has the editor open.
    fn edits(&self, ctx: &Context) -> bool {
        self.editor.is_some() && self.owner == Some(ctx.viewport_id())
    }

    fn may_leave(&mut self, ctx: &Context, way: &str) -> bool {
        let editor = self.editor.as_mut();
        editor.is_none_or(|editor| editor.may_leave(ctx, way))
    }

    fn start(&mut self, ctx: &Context, editor: Editor) {
        let viewport = ctx.viewport_id();
        let way = editor.saved.as_ref().map_or(ADD, |record| &record.id);
        if self.owner.is_none_or(|owner| owner == viewport) && self.may_leave(ctx, way) {
            self.message = None;
            self.owner = Some(viewport);
            self.editor = Some(editor);
            repaint(ctx);
        }
    }

    fn press(&mut self, ctx: &Context, press: Option<Press>, kind: Kind) {
        let today = self.today();
        let editor = match press {
            Some(Press::Add) if self.problem.is_none() => {
                let record = Record {
                    kind,
                    ..Record::default()
                };
                Editor::add(record, today)
            }
            Some(Press::Open(index)) => Editor::edit(&self.records()[index], Step::Summary, today),
            _ => return,
        };
        self.start(ctx, editor);
    }

    /// The editor in the main window, over the page that is drawn behind it.
    fn sheet(&mut self, ui: &Ui, held: &(Key, Overview)) {
        let mut sheet = std::mem::take(&mut self.sheet);
        let outcome = self.drawer(ui, held, &mut sheet, true);
        self.sheet = sheet;
        self.finish(ui.ctx(), outcome);
    }

    /// The editor in the drawer of the Dashboard, or in one from `below`.
    fn drawer(
        &mut self,
        ui: &Ui,
        held: &(Key, Overview),
        view: &mut Panel,
        below: bool,
    ) -> Option<Outcome> {
        if !self.edits(ui.ctx()) {
            view.drawn = None;
            view.drawer.rest(ui);
            return None;
        }
        let mut editor = self.editor.take()?;
        let step = editor.step();
        let saved = editor.saved.as_ref().map(|record| record.id.clone());
        let now = Some((step, saved));
        if view.drawn.is_none() {
            let clicked = ui.ctx().interaction_snapshot(|now| now.clicked);
            let focused = || ui.ctx().memory(|memory| memory.focused());
            view.drawer
                .open(clicked.or_else(focused).unwrap_or(ui.scope_id()));
        } else if view.drawn != now {
            view.drawer.turn_to(0.0);
        }
        view.drawn = now;
        let (title, subtitle) = editor.heading(ui, held.0.today);
        let head = drawer::Head {
            mark: None,
            title: &title,
            subtitle: &subtitle,
            tall: !below,
            // The sheet asks before it throws something away.
            form: step == Step::Form && !below,
            sheet: true,
            below,
        };
        editor.beside = if below { drawer::BESIDE } else { 0.0 };
        // Holding Escape asks and doesn't answer.
        let held_down = ui.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Escape,
                        repeat: true,
                        ..
                    }
                )
            })
        });
        let data = self.data(held);
        let shown = view.drawer.panel(ui, head, |drawer, ui, height| {
            if step == Step::Picker {
                return drawer.body(ui, height, |ui| {
                    let outcome = editor.ui(ui, data);
                    if below {
                        ui.add_space(14.0);
                    }
                    outcome
                });
            }
            let footer = if below { 50.0 } else { FOOTER };
            let mut foot = ui.available_rect_before_wrap();
            let outcome = drawer.body(ui, height - footer, |ui| editor.ui(ui, data));
            foot.min.y = if below {
                ui.cursor().top()
            } else {
                foot.top() + height - footer
            };
            foot.set_height(footer);
            ui.expand_to_include_rect(foot);
            let line = egui::Stroke::new(1.0, drawer::line(ui));
            if below {
                let tint = Look::of(ui).surface(0.55);
                let corners = egui::CornerRadius {
                    sw: 12,
                    se: 12,
                    ..Default::default()
                };
                ui.painter().rect_filled(foot, corners, tint);
            }
            ui.painter().hline(foot.x_range(), foot.top(), line);
            let inside = if below {
                egui::Rect::from_min_max(
                    foot.min + egui::vec2(14.0, 10.0),
                    foot.max - egui::vec2(14.0, 14.0),
                )
            } else {
                foot.shrink2(egui::vec2(18.0, 12.0))
            };
            let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(inside));
            editor.footer(&mut foot, data).or(outcome)
        });
        let closed = shown.closed && !held_down && editor.may_leave(ui.ctx(), CLOSE);
        self.editor = Some(editor);
        shown.contents.or(closed.then_some(Outcome::Close))
    }

    fn finish(&mut self, ctx: &Context, outcome: Option<Outcome>) {
        let Some(outcome) = outcome else {
            return;
        };
        let today = self.today();
        let shown = self.editor.as_ref().and_then(|editor| editor.saved.clone());
        let result = match outcome {
            Outcome::Save { record, restyled } => self.put(shown.as_ref(), *record, restyled),
            Outcome::Delete => shown
                .as_ref()
                .map_or(Ok(Saved::Done), |shown| self.delete(shown)),
            Outcome::Open(id) => {
                if !self.may_leave(ctx, &id) {
                    return;
                }
                let record = self.records().iter().find(|record| record.id == id);
                if let Some(record) = record {
                    self.editor = Some(Editor::edit(record, Step::Summary, today));
                }
                return repaint(ctx);
            }
            Outcome::Add(record) => {
                self.editor = Some(Editor::add(*record, today));
                return repaint(ctx);
            }
            Outcome::Close => Ok(Saved::Done),
        };
        match (result, &mut self.editor) {
            (Ok(Saved::Sent), Some(_)) => self.sent_from_editor(),
            // What was typed stays until it is saved.
            (Err(error), Some(editor)) => editor.error = Some(error.into()),
            _ => self.close(),
        }
        repaint(ctx);
    }

    fn close(&mut self) {
        self.editor = None;
        self.owner = None;
    }

    fn report(&self, data: Data<'_>) -> Report {
        let today = data.key.today;
        let records = data.records.iter().map(|record| {
            let terms = record
                .current(today)
                .map_or(&record.terms, |plan| &plan.terms);
            let balance = data.balance(record);
            RecordReport {
                id: record.id.clone(),
                service: record.service_key(),
                account: record.custom_account_name.clone(),
                status: record.status(today),
                price: currency::recorded_price(&terms.currency, terms.amount_minor),
                next_renewal: record.next_renewal(today),
                ends: record.ends(),
                topped_up: record.topped_up(),
                topped_up_this_month: record.topped_up_in_month(today),
                balance: balance.map(|reading| reading.balance),
            }
        });
        let services = data.overview.groups.iter().map(|group| ServiceReport {
            service: group.key.clone(),
            monthly_usd: group.monthly,
            usage: group.usage,
        });
        let failed = self.problem.or(self.message).map(str::to_owned);
        Report {
            records: records.collect(),
            services: services.collect(),
            monthly_usd: data.overview.monthly,
            paid_this_year_usd: data.overview.paid_this_year,
            paid_usd: data.overview.paid,
            month_worth: data.overview.month_worth,
            year_worth: data.overview.year_worth,
            error: self
                .editor
                .as_ref()
                .and_then(|editor| editor.error.as_ref())
                .map(|error| error.text(Language::English))
                .or(failed),
        }
    }

    /// Sets the day a replay runs on, or saves a record in the shared format. One with the id of
    /// a saved record replaces it.
    pub(super) fn replay(&mut self, day: Option<NaiveDate>, record: Option<Value>) {
        self.replay_day = day.or(self.replay_day);
        if let Some(record) = record {
            let document = serde_json::json!({ "version": 2, "subscriptions": [record] });
            self.message = match Document::parse(document) {
                Ok(mut document) => {
                    let record = document.subscriptions.remove(0);
                    let mut saved = self.records().iter();
                    let shown = saved.find(|saved| saved.id == record.id).cloned();
                    self.put(shown.as_ref(), record, false).err()
                }
                Err(_) => Some(UNFIT),
            };
        }
        self.replay_pending = true;
    }

    /// Whether a record is in another currency than dollars.
    pub(super) fn in_another_currency(&self) -> bool {
        let mut records = self.records().iter();
        records.any(|record| record.terms.currency != "USD")
    }

    /// How many records cost something now, and what they add up to for the month.
    fn monthly(&self, rates: currency::BillingRates, language: Language) -> (usize, String) {
        let today = self.today();
        let live = self
            .records()
            .iter()
            .filter(|record| !matches!(record.status(today), Status::Ended | Status::Scheduled));
        let total: f64 = live
            .clone()
            .map(|record| record.monthly_usd(today, rates))
            .sum();
        (live.count(), monthly_total(language, rates, total))
    }

    pub(super) fn settings_summary(
        &self,
        rates: currency::BillingRates,
        language: Language,
    ) -> String {
        if self.problem.is_some() {
            return language.phrase("Unavailable").into();
        }
        if self.records().is_empty() {
            return language.phrase("None yet").into();
        }
        let (count, total) = self.monthly(rates, language);
        language.fill(
            "{count} · {total} / mo",
            &[("count", &count), ("total", &total)],
        )
    }

    /// Whether the main window has a form open.
    #[cfg(test)]
    pub(super) fn plan_form_open(&self) -> bool {
        self.owner == Some(ViewportId::ROOT) && self.editor.is_some()
    }

    /// Closes what a window or page that goes away had open. A form with unsaved changes waits
    /// there until it is shown again.
    pub(super) fn close_dialogs(&mut self, ctx: &Context, viewport: ViewportId) {
        let changed = self.editor.as_ref().is_some_and(Editor::changed);
        if self.owner == Some(viewport) && !changed {
            self.close();
            repaint(ctx);
        }
    }
}

/// A total for one month with its cents, or that it is unavailable without a rate.
fn monthly_total(language: Language, rates: currency::BillingRates, usd: f64) -> String {
    if usd.is_finite() {
        rates.display().cost(usd, 0, 0)
    } else {
        language.phrase("Unavailable").into()
    }
}

pub(super) fn repaint(ctx: &Context) {
    ctx.request_repaint_of(ViewportId::ROOT);
    ctx.request_repaint_of(dashboard_window::id());
}

#[cfg(test)]
#[path = "billing/tests.rs"]
mod tests;

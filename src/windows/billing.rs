//! Saved subscriptions and top-ups: where they are kept, and the places that show and edit them.

use super::billing_calendar::Calendar;
use super::billing_cards::{self as cards, Press};
use super::billing_editor::{Armed, Editor, Outcome, Step};
use super::billing_services::Account;
use super::billing_summary::{self as summary, Data, Filter, Key, Overview, Worth};
use super::subscriptions::{Binding, Document, Kind, Record, Status, Unreadable};
use super::{
    BenchmarkEvent, billing_history, billing_services as services, currency, dashboard_window,
    data_card, emit_benchmark, limit_settings,
};
use crate::desktop_locale::Language;
use crate::desktop_look::rows::note;
use crate::profile_json;
use crate::usage::{ModelReport, YearUsage};
use chrono::{DateTime, Local, NaiveDate, SecondsFormat, TimeDelta, Utc};
use eframe::egui::{self, Context, Ui, ViewportId};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) use super::billing_summary::Frame;

const DAMAGED: &str = "Some saved subscriptions could not be read. The files are unchanged, and nothing can be saved until they can be read.";
const NEWER: &str = "These subscriptions were saved by a newer version. They are unchanged, and this version can't show or edit them.";
const STALE: &str = "This list was changed elsewhere first. It has been reloaded — check it and make your change again.";
const WRITE_FAILED: &str =
    "Could not write to disk, so nothing was saved. Your records are unchanged.";
const UNFIT: &str = "This record can't be saved as it is. Your records are unchanged.";
const GONE: &str = "This record was deleted elsewhere, so changes can no longer be saved.";
const CHANGED: &str =
    "This record was changed elsewhere. Close and reopen it to see the latest version.";
/// The page is laid out in two columns from this width.
const WIDE: f32 = 760.0;
const DRAWER: f32 = 400.0;

#[derive(Default)]
pub(super) struct DashboardView {
    list: cards::View,
    pub(super) calendar: Calendar,
    pub(super) history: billing_history::View,
    reported: Option<Report>,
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
    /// Why the saved list can't be changed.
    problem: Option<&'static str>,
    /// The last change that failed outside the editor.
    message: Option<&'static str>,
    /// Moves on with every change to the records or accounts.
    revision: u64,
    accounts: Vec<Account>,
    overview: Option<(Key, Overview)>,
    /// The year's costs, with the records, day and usage they were added up from.
    year: Option<((u64, NaiveDate, u64), summary::ServiceCosts)>,
    editor: Option<Editor>,
    /// The window the editor is open in.
    owner: Option<ViewportId>,
    /// The row in Settings whose delete button waits for a second press.
    armed: Armed<String>,
    pages: [cards::View; 2],
    replay_day: Option<NaiveDate>,
    replay_pending: bool,
}

/// Reads the saved list. Until it is first saved, that is the two older files.
fn read(directory: &Path) -> (Document, Option<&'static str>) {
    let path = directory.join("billing.json");
    match profile_json::read::<Value>(&path) {
        Ok(Value::Null) if matches!(path.try_exists(), Ok(false)) => {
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

/// The time of a change, always later than the one before it.
fn stamp(previous: &str) -> String {
    let previous = DateTime::parse_from_rfc3339(previous)
        .ok()
        .and_then(|time| time.to_utc().checked_add_signed(TimeDelta::milliseconds(1)));
    let now = Utc::now();
    previous
        .map_or(now, |previous| previous.max(now))
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Billing {
    pub(super) fn open(directory: &Path) -> Self {
        let (document, problem) = read(directory);
        Self {
            directory: directory.into(),
            document,
            problem,
            message: None,
            revision: 0,
            accounts: Vec::new(),
            overview: None,
            year: None,
            editor: None,
            owner: None,
            armed: Armed(None),
            pages: [Filter::All, Filter::TopUps].map(cards::View::filtered),
            replay_day: None,
            replay_pending: false,
        }
    }

    pub(super) fn today(&self) -> NaiveDate {
        self.replay_day.unwrap_or_else(|| Local::now().date_naive())
    }

    fn records(&self) -> &[Record] {
        &self.document.subscriptions
    }

    fn reload(&mut self) {
        (self.document, self.problem) = read(&self.directory);
        self.message = None;
        self.armed.0 = None;
        self.revision += 1;
    }

    /// Writes a new list, unless the one on disk is no longer the one it was made from.
    fn save(&mut self, records: Vec<Record>) -> Result<(), &'static str> {
        if let Some(problem) = self.problem {
            return Err(problem);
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
        write(&self.directory, &next)?;
        self.document = next;
        self.armed.0 = None;
        self.message = None;
        self.revision += 1;
        Ok(())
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
    ) -> Result<(), &'static str> {
        let place = shown.map(|shown| self.position(shown)).transpose()?;
        record.updated_at = stamp(&record.updated_at);
        let mut records = self.document.subscriptions.clone();
        if record.is_custom() {
            let service = record.service_key();
            let mut others = records.iter_mut().filter(|other| {
                other.service_key() == service && shown.is_none_or(|shown| shown.id != other.id)
            });
            if restyled {
                for other in others {
                    other.custom_color.clone_from(&record.custom_color);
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

    fn delete(&mut self, shown: &Record) -> Result<(), &'static str> {
        let index = self.position(shown)?;
        let mut records = self.document.subscriptions.clone();
        records.remove(index);
        self.save(records)
    }

    /// Names the account Codex is signed in to, so records can be bound to it.
    pub(super) fn set_codex_account(&mut self, key: Option<&str>) {
        let known = self
            .accounts
            .first()
            .map(|account| account.binding.account_key.as_str());
        if known == key {
            return;
        }
        self.accounts = key
            .map(|key| Account {
                service: "codex".into(),
                binding: Binding {
                    account_key: key.into(),
                    ..Binding::default()
                },
            })
            .into_iter()
            .collect();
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
        if frame.day != Local::now().date_naive() {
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
        let held = self.overview(ui.ctx(), frame);
        let data = self.data(&held);
        let (history, calendar) = (&mut view.history, &mut view.calendar);
        let mut summary = |ui: &mut Ui| {
            data_card(ui, |ui| {
                let press = cards::kpis(ui, data);
                ui.add_space(8.0);
                history.draw(ui, data, benchmark);
                press
            })
        };
        let (press, opened) = if ui.available_width() < WIDE {
            (summary(ui), calendar.draw(ui, data, benchmark))
        } else {
            ui.horizontal_top(|ui| {
                let gap = ui.spacing().item_spacing.x;
                let side = (ui.available_width() * 0.34).clamp(280.0, 360.0);
                let main = ui.available_width() - side - gap;
                let column = egui::Layout::top_down(egui::Align::Min);
                let press = ui
                    .allocate_ui_with_layout(egui::vec2(main, 0.0), column, summary)
                    .inner;
                let opened = ui
                    .allocate_ui_with_layout(egui::vec2(side, 0.0), column, |ui| {
                        calendar.draw(ui, data, benchmark)
                    })
                    .inner;
                (press, opened)
            })
            .inner
        };
        ui.add_space(8.0);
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
        let outcome = self.drawer(ui, &held);
        self.finish(ui.ctx(), outcome);
        self.overview = Some(held);
    }

    /// The Subscriptions page of the main window, or its Top-ups page.
    pub(super) fn page(&mut self, ui: &mut Ui, frame: Frame, kind: Kind) {
        let place = usize::from(kind == Kind::TopUp);
        egui::ScrollArea::vertical()
            .id_salt(("billing-page", place))
            .show(ui, |ui| {
                self.banner(ui);
                let held = self.overview(ui.ctx(), frame);
                if self.edits(ui.ctx()) {
                    let outcome = self.contents(ui, &held);
                    self.finish(ui.ctx(), outcome);
                } else {
                    let mut view = std::mem::take(&mut self.pages[place]);
                    let data = self.data(&held);
                    let press = cards::kpis(ui, data);
                    ui.add_space(8.0);
                    let press = cards::list(ui, data, &mut view).or(press);
                    self.pages[place] = view;
                    self.press(ui.ctx(), press, kind);
                }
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
                ui.colored_label(ui.visuals().error_fg_color, message);
                if self.problem.is_some() && ui.button("Reload saved subscriptions").clicked() {
                    self.reload();
                    repaint(ui.ctx());
                }
            });
        }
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

    fn start(&mut self, ctx: &Context, editor: Editor) {
        let viewport = ctx.viewport_id();
        if self.owner.is_none_or(|owner| owner == viewport) {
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

    /// Draws the editor's contents wherever this window holds them.
    fn contents(&mut self, ui: &mut Ui, held: &(Key, Overview)) -> Option<Outcome> {
        let mut editor = self.editor.take()?;
        let outcome = editor.ui(ui, self.data(held));
        self.editor = Some(editor);
        outcome
    }

    /// The panel at the right of the Dashboard that holds the editor. Nothing in the editor
    /// depends on it, so its contents can move to another panel as they are.
    fn drawer(&mut self, ui: &Ui, held: &(Key, Overview)) -> Option<Outcome> {
        if !self.edits(ui.ctx()) {
            return None;
        }
        let id = egui::Id::unique("billing-drawer");
        let window = ui.ctx().viewport_rect().size();
        let area = egui::Modal::default_area(id).anchor(egui::Align2::RIGHT_TOP, egui::Vec2::ZERO);
        let frame = egui::Frame::popup(ui.style())
            .corner_radius(0)
            .inner_margin(14);
        let modal = egui::Modal::new(id).area(area).frame(frame);
        let response = modal.show(ui.ctx(), |ui| {
            ui.set_width(DRAWER.min(window.x - 40.0));
            ui.set_height((window.y - 30.0).max(80.0));
            let title = self.editor.as_ref().map_or("", Editor::title);
            let closed = ui
                .horizontal(|ui| {
                    ui.heading(title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let close = ui.button("×");
                        close.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, "Close")
                        });
                        close.clicked()
                    })
                    .inner
                })
                .inner;
            let outcome = egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.contents(ui, held))
                .inner;
            if closed {
                Some(Outcome::Close)
            } else {
                outcome
            }
        });
        // A press outside leaves the summary, but never throws away a form.
        let typing = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.step() == Step::Form);
        let left = response.should_close() && !(typing && response.backdrop_response.clicked());
        response.inner.or(left.then_some(Outcome::Close))
    }

    fn finish(&mut self, ctx: &Context, outcome: Option<Outcome>) {
        let Some(outcome) = outcome else {
            return;
        };
        let today = self.today();
        let shown = self.editor.as_ref().and_then(|editor| editor.saved.clone());
        let result = match outcome {
            Outcome::Save { record, restyled } => self.put(shown.as_ref(), *record, restyled),
            Outcome::Delete => shown.as_ref().map_or(Ok(()), |shown| self.delete(shown)),
            Outcome::Open(id) => {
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
            Outcome::Close => Ok(()),
        };
        match (result, &mut self.editor) {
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
            let balance = record.balance(data.key.frame.rates);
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
                .and_then(|editor| editor.error.clone())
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

    /// How many records cost something now, and what they add up to for the month.
    fn monthly(&self, rates: currency::BillingRates) -> (usize, String) {
        let today = self.today();
        let live = self
            .records()
            .iter()
            .filter(|record| !matches!(record.status(today), Status::Ended | Status::Scheduled));
        let total: f64 = live
            .clone()
            .map(|record| record.monthly_usd(today, rates))
            .sum();
        let total = if total.is_finite() {
            rates.display().cost(total, 0, 0)
        } else {
            "Unavailable".into()
        };
        (live.count(), total)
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
        let (count, total) = self.monthly(rates);
        language.fill(
            "{count} · {total} / mo",
            &[("count", &count), ("total", &total)],
        )
    }

    /// The Subscriptions section in Settings: each record in a row, with the form under it.
    /// Returns true when the top-ups should open.
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, rates: currency::BillingRates) -> bool {
        note(ui, "Record what you actually pay for each AI account.");
        self.banner(ui);
        let ctx = ui.ctx().clone();
        let today = self.today();
        let free = self.owner.is_none_or(|owner| owner == ctx.viewport_id());
        // The form reads the records and accounts, but none of the totals.
        let held = self.edits(&ctx).then(|| {
            let key = Key {
                revision: self.revision,
                today,
                frame: Frame {
                    day: today,
                    rates,
                    month: None,
                    year: None,
                },
            };
            (key, Overview::new(&[], &key))
        });
        let shown: Option<Option<String>> = held.as_ref().and(self.editor.as_ref()).map(|editor| {
            let saved = editor.saved.as_ref();
            saved.map(|record| record.id.clone())
        });
        let mut outcome = None;
        let mut open_top_ups = false;
        let mut start = None;
        let mut delete = None;
        for index in 0..self.records().len() {
            let record = &self.records()[index];
            let (title, details) = settings_text(&ctx, record, today);
            let (id, top_ups) = (record.id.clone(), record.kind == Kind::TopUp);
            let editing = shown == Some(Some(id.clone()));
            ui.push_id(&id, |ui| {
                ui.label(title);
                note(ui, details);
                ui.add_enabled_ui(free, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if top_ups {
                            open_top_ups |= ui.button("Edit top-ups").clicked();
                        } else if editing {
                            if ui.button("Cancel").clicked() {
                                outcome = Some(Outcome::Close);
                            }
                        } else if ui.button("Edit").clicked() {
                            start = Some(index);
                        }
                        let label = if self.armed.is(&id) {
                            "Click again to delete"
                        } else {
                            "Delete"
                        };
                        if ui.button(label).clicked() && self.armed.press(&ctx, &id) {
                            delete = Some(index);
                        }
                    });
                });
                if let Some(held) = held.as_ref().filter(|_| editing) {
                    let pressed = ui.group(|ui| self.contents(ui, held)).inner;
                    outcome = outcome.take().or(pressed);
                }
            });
            ui.separator();
        }
        if self.records().is_empty() && self.problem.is_none() {
            note(ui, "No subscriptions yet");
        }
        let adding = shown == Some(None);
        let button = egui::Button::new("Add subscription").selected(adding);
        let can_add = free && self.problem.is_none();
        let pressed = ui.add_enabled(can_add, button).clicked();
        if let Some(held) = held.as_ref().filter(|_| adding) {
            let inner = ui.group(|ui| self.contents(ui, held)).inner;
            outcome = if pressed { Some(Outcome::Close) } else { inner };
        } else if pressed {
            self.press(&ctx, Some(Press::Add), Kind::Subscription);
        }
        if !self.records().is_empty() {
            ui.strong(format!("Total {} / month", self.monthly(rates).1));
        }
        if let Some(index) = start {
            let editor = Editor::edit(&self.records()[index], Step::Form, today);
            self.start(&ctx, editor);
        }
        self.finish(&ctx, outcome);
        if let Some(index) = delete {
            let record = self.records()[index].clone();
            self.message = self.delete(&record).err();
            if self.message.is_none() && shown == Some(Some(record.id)) {
                self.close();
            }
            repaint(&ctx);
        }
        open_top_ups
    }

    /// Whether the main window has a form open.
    pub(super) fn plan_form_open(&self) -> bool {
        self.owner == Some(ViewportId::ROOT) && self.editor.is_some()
    }

    pub(super) fn close_dialogs(&mut self, ctx: &Context, viewport: ViewportId) {
        self.armed.0 = None;
        if self.owner == Some(viewport) {
            self.close();
            repaint(ctx);
        }
    }
}

/// A row in Settings, as in "Codex · Personal" over "Plus · $20.00 USD / mo · renews 2026-03-31".
fn settings_text(ctx: &Context, record: &Record, today: NaiveDate) -> (String, String) {
    let masked = |text: &str| limit_settings::account_label(ctx, text).into_owned();
    let account = if record.bound() {
        services::label(&record.binding)
    } else {
        record.custom_account_name.clone()
    };
    let mut title = services::name(record).to_owned();
    if !account.is_empty() {
        title = format!("{title} · {}", masked(&account));
    }
    if record.kind == Kind::TopUp {
        let code = &record.terms.currency;
        let month = currency::recorded_price(code, record.topped_up_in_month(today));
        let last = record.top_ups.first();
        let last = last.map_or_else(String::new, |entry| format!(" · last {}", entry.date));
        return (title, format!("{month} this month{last}"));
    }
    let terms = record
        .current(today)
        .map_or(&record.terms, |plan| &plan.terms);
    let mut parts = Vec::new();
    if !terms.plan_name.is_empty() {
        parts.push(masked(&terms.plan_name));
    }
    let price = currency::recorded_price(&terms.currency, terms.amount_minor);
    parts.push(format!("{price} / {}", cards::cadence(terms)));
    if let Some(renewal) = record.next_renewal(today) {
        parts.push(format!("renews {renewal}"));
    } else if let Some(end) = record.ends() {
        parts.push(format!("ends {end}"));
    }
    (title, parts.join(" · "))
}

pub(super) fn repaint(ctx: &Context) {
    ctx.request_repaint_of(ViewportId::ROOT);
    ctx.request_repaint_of(dashboard_window::id());
}

#[cfg(test)]
#[path = "billing/tests.rs"]
mod tests;

use crate::hub::history::{RangeTotal, parse_date};
use crate::hub_client::{Connection, HistoryReply, State, Status};
use chrono::{Days, Local, NaiveDate};
use eframe::egui::{CollapsingHeader, TextEdit, Ui};
use std::sync::Arc;

use super::super::{BenchmarkEvent, emit_benchmark, format_tokens};

#[derive(Clone, Copy, PartialEq)]
struct DateRange {
    first: NaiveDate,
    through: NaiveDate,
}

#[derive(Default)]
pub(super) struct HistoryView {
    from: String,
    through: String,
    selected: Option<DateRange>,
    requested: Option<Arc<str>>,
    reply: Option<HistoryReply>,
    reported: Option<(DateRange, Option<RangeTotal>)>,
}

impl HistoryView {
    pub(super) fn ui(&mut self, ui: &mut Ui) {
        CollapsingHeader::new("Hub history").show(ui, |ui| {
            if self.from.is_empty() && self.through.is_empty() && self.selected.is_none() {
                let today = Local::now().date_naive();
                self.from = today
                    .checked_sub_days(Days::new(6))
                    .unwrap_or(today)
                    .to_string();
                self.through = today.to_string();
            }
            ui.horizontal_wrapped(|ui| {
                let from = ui.label("From");
                ui.add(
                    TextEdit::singleline(&mut self.from)
                        .desired_width(94.0)
                        .char_limit(10),
                )
                .labelled_by(from.id);
                let through = ui.label("Through");
                ui.add(
                    TextEdit::singleline(&mut self.through)
                        .desired_width(94.0)
                        .char_limit(10),
                )
                .labelled_by(through.id);
            });
            if ui.button("Show Hub usage").clicked() {
                self.select();
                ui.ctx().request_repaint();
            }
            let Some(range) = self.selected else {
                if self.date_range().is_none() {
                    ui.label("Enter dates in YYYY-MM-DD format with From on or before Through.");
                }
                return;
            };
            match self.reply.as_ref().map(|(_, result)| result) {
                Some(Ok(history)) => {
                    if let Some(total) = history.range(range.first, range.through) {
                        ui.label(format!("{} through {}", range.first, range.through));
                        if total.reported_days == 0 {
                            ui.label("The Hub has no daily rows for this range.");
                        } else {
                            ui.label(format!(
                                "{} tokens · ${:.4} reported cost",
                                format_tokens(total.tokens),
                                total.cost
                            ));
                            if total.unpriced_tokens > 0 {
                                ui.label(format!(
                                    "{} tokens without a price",
                                    format_tokens(total.unpriced_tokens)
                                ));
                            }
                        }
                        if !total.complete {
                            ui.label("Some device history or dates are missing or unverified.");
                        }
                    } else {
                        ui.label("The Hub could not total this range.");
                    }
                }
                Some(Err(error)) => {
                    ui.label(*error);
                }
                None => {
                    ui.label("Reading Hub history…");
                }
            }
        });
    }

    fn date_range(&self) -> Option<DateRange> {
        let first = parse_date(&self.from)?;
        let through = parse_date(&self.through)?;
        (first <= through).then_some(DateRange { first, through })
    }

    fn select(&mut self) {
        if let Some(range) = self.date_range() {
            if self.selected == Some(range) {
                self.requested = None;
                self.reply = None;
                self.reported = None;
            }
            self.selected = Some(range);
        } else {
            self.selected = None;
        }
    }

    pub(super) fn benchmark(&mut self, from: NaiveDate, through: NaiveDate) {
        self.from = from.to_string();
        self.through = through.to_string();
        self.select();
    }

    pub(super) fn poll(&mut self, connection: &Connection, state: &State, benchmark: bool) {
        let revision = state
            .snapshot
            .as_ref()
            .filter(|_| state.status == Status::Connected)
            .map(|snapshot| &snapshot.history_revision);
        while let Some((requested, response)) = connection.history_reply() {
            if revision == Some(&requested) {
                self.reply = Some((requested, response));
            }
        }
        let Some(revision) = revision else {
            self.requested = None;
            self.reply = None;
            self.reported = None;
            return;
        };
        if self
            .reply
            .as_ref()
            .is_some_and(|(received, _)| received != revision)
        {
            self.reply = None;
        }
        let Some(range) = self.selected else { return };
        if self.requested.as_ref() != Some(revision)
            && connection.fetch_history(Arc::clone(revision))
        {
            self.requested = Some(Arc::clone(revision));
        }
        if benchmark && let Some((_, result)) = &self.reply {
            let marker = (
                range,
                result
                    .as_ref()
                    .ok()
                    .and_then(|history| history.range(range.first, range.through)),
            );
            if self.reported != Some(marker) {
                self.reported = Some(marker);
                emit_benchmark(BenchmarkEvent::HubHistory {
                    from: range.first,
                    through: range.through,
                    total: marker.1,
                });
            }
        }
    }
}

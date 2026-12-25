//! The Subscriptions section in Settings: one card with a heading for each service and its plans
//! under it. A click on a plan opens its form there.

use super::cards::RowText;
use super::summary::{Group, Member};
use super::*;
use crate::desktop_locale::Text;
use crate::desktop_look::{Look, bold_font, font, outlined, paint, scaled};
use eframe::egui::{
    Align2, CornerRadius, Rect, RichText, Sense, Stroke, StrokeKind, WidgetInfo, pos2, vec2,
};

/// The space at both ends of a row.
const EDGE: f32 = 10.0;
const HEADING: f32 = 34.0;
const ROW: f32 = 40.5;
/// A note or a warning under the two lines of a row.
const MORE: f32 = 13.5;
const CORNER: u8 = 10;

/// What a click in the list asks for.
enum Ask {
    Open(usize),
    Close,
    Add(Box<Record>),
}

impl Billing {
    pub(in crate::windows) fn settings_ui(&mut self, ui: &mut Ui, rates: currency::BillingRates) {
        note(ui, "Record what you actually pay for each AI account.");
        self.banner(ui);
        let ctx = ui.ctx().clone();
        let today = self.today();
        let free = self.owner.is_none_or(|owner| owner == ctx.viewport_id()) && !self.saving();
        let frame = Frame {
            day: today,
            rates,
            month: None,
            year: None,
        };
        let held = self.overview(&ctx, frame);
        let shown: Option<Option<String>> =
            self.editor
                .as_ref()
                .filter(|_| self.edits(&ctx))
                .map(|editor| {
                    let saved = editor.saved.as_ref();
                    saved.map(|record| record.id.clone())
                });
        let mut ask = None;
        let adding = shown == Some(None);
        let bar = ui.horizontal(|ui| {
            let asks = self.asks(shown.is_some(), ADD);
            let text = if asks { DISCARD } else { "Add subscription" };
            let can_add = free && self.problem.is_none();
            let label = bold_font(ui, 11.0);
            let button = |ui: &mut Ui| rows::outlined_button(ui, icons::PLUS, text, label, None);
            if ui.add_enabled_ui(can_add, button).inner.clicked() {
                ask = Some(if adding {
                    Ask::Close
                } else {
                    Ask::Add(Box::default())
                });
            }
            let statuses = self.records().iter().map(|record| record.status(today));
            let ended = statuses.filter(|status| *status == Status::Ended).count();
            if ended > 0 {
                let text = fill(ui, "Ended {count}", &[("count", &ended)]);
                let accent = self.settings_ended.then_some(Look::of(ui).accent);
                let label = font(ui, 10.0);
                let end = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(end, |ui| {
                    let toggle = rows::outlined_button(ui, icons::ARCHIVE, &text, label, accent);
                    if toggle.clicked() {
                        self.settings_ended = !self.settings_ended;
                    }
                });
            }
        });
        let mut outcome = None;
        // A new record has no row yet, and one deleted elsewhere has none any more.
        let apart = shown.as_ref().is_some_and(|shown| {
            let mut records = self.records().iter();
            !records.any(|record| Some(&record.id) == shown.as_ref())
        });
        if apart {
            outcome = rows::frame(ui, |ui| self.contents(ui, &held));
        }
        if self.records().is_empty() {
            if self.problem.is_none() {
                note(ui, "No subscriptions yet");
            }
        } else {
            ui.add_space(6.0);
            let (asked, pressed) = self.settings_list(ui, &held, shown.flatten(), free);
            (ask, outcome) = (ask.or(asked), outcome.or(pressed));
            let total = self.monthly(rates, desktop_locale::language(ui)).1;
            let total = fill(ui, "Total {total} / month", &[("total", &total)]);
            let total = RichText::new(total).font(font(ui, 11.0));
            let end = egui::Layout::top_down(egui::Align::Max);
            ui.with_layout(end, |ui| {
                ui.label(total);
                if held.1.estimated {
                    note(ui, summary::ESTIMATED);
                }
            });
        }
        self.overview = Some(held);
        match ask {
            Some(Ask::Open(index)) => {
                let editor = Editor::edit(&self.records()[index], Step::Form, today);
                self.start(&ctx, editor);
            }
            Some(Ask::Add(record)) => {
                self.start(&ctx, Editor::add(*record, today));
                // The form of a new record opens above the list.
                ui.scroll_to_rect(bar.response.rect, None);
            }
            Some(Ask::Close) if self.may_leave(&ctx, CLOSE) => outcome = Some(Outcome::Close),
            _ => (),
        }
        self.finish(&ctx, outcome);
    }

    /// Whether leaving the open form this way waits for a second click.
    fn asks(&self, open: bool, way: &str) -> bool {
        let editor = self.editor.as_ref().filter(|_| open);
        editor.is_some_and(|editor| editor.asks(way))
    }

    fn settings_list(
        &mut self,
        ui: &mut Ui,
        held: &(Key, Overview),
        shown: Option<String>,
        free: bool,
    ) -> (Option<Ask>, Option<Outcome>) {
        let look = Look::of(ui);
        let (mut ask, mut outcome) = (None, None);
        let card = egui::Frame::new()
            .fill(look.sunken.gamma_multiply(0.3))
            .stroke(Stroke::new(1.0, look.line(0.138)))
            .corner_radius(CORNER);
        card.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if !free {
                ui.disable();
            }
            let id = |member: &Member| self.records()[member.record].id.clone();
            let listed = |member: &&Member| {
                member.status != Status::Ended
                    || self.settings_ended
                    || shown.as_ref() == Some(&id(member))
            };
            let groups: Vec<_> = held
                .1
                .groups
                .iter()
                .map(|group| {
                    (
                        group,
                        group.records.iter().filter(listed).collect::<Vec<_>>(),
                    )
                })
                .filter(|(_, members)| !members.is_empty())
                .collect();
            for (place, (group, members)) in groups.iter().enumerate() {
                if heading(ui, self.data(held), group, members.len(), place == 0) {
                    ask = Some(Ask::Add(self.sibling(group)));
                }
                for (line, member) in members.iter().enumerate() {
                    let id = self.records()[member.record].id.clone();
                    let editing = shown.as_ref() == Some(&id);
                    let way = if editing { CLOSE } else { &id };
                    let asks = self.asks(self.edits(ui.ctx()), way);
                    let last = place + 1 == groups.len() && line + 1 == members.len() && !editing;
                    let state = [line > 0, editing, asks, last];
                    if row(ui, self.data(held), group, member, state) {
                        ask = Some(if editing {
                            Ask::Close
                        } else {
                            Ask::Open(member.record)
                        });
                    }
                    if editing {
                        let inside = egui::Frame::new().inner_margin(EDGE);
                        let pressed = inside.show(ui, |ui| self.contents(ui, held)).inner;
                        outcome = outcome.take().or(pressed);
                    }
                }
            }
        });
        (ask, outcome)
    }

    /// Another record for the service of a group. One of your own services keeps its look.
    fn sibling(&self, group: &Group) -> Box<Record> {
        let lead = &self.records()[group.lead];
        let mut record = Box::new(Record {
            provider: lead.provider.clone(),
            ..Record::default()
        });
        if lead.is_custom() {
            record.custom_name.clone_from(&lead.custom_name);
            record.custom_color.clone_from(&lead.custom_color);
            record.custom_icon.clone_from(&lead.custom_icon);
            record.custom_icon_monochrome = lead.custom_icon_monochrome;
        }
        record
    }
}

/// The logo and the name of a service with the count and the total of its plans. Returns whether
/// its add button was pressed.
fn heading(ui: &mut Ui, data: Data<'_>, group: &Group, count: usize, first: bool) -> bool {
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, HEADING)));
    let corner = if first { CORNER } else { 0 };
    let corners = CornerRadius {
        nw: corner,
        ne: corner,
        ..CornerRadius::ZERO
    };
    let painter = ui.painter();
    painter.rect_filled(rect, corners, look.overlay(0.025));
    if !first {
        let line = Stroke::new(1.0, look.line(0.138));
        painter.hline(rect.x_range(), rect.top(), line);
    }
    let middle = rect.center().y + 1.0;
    let square = |x| Rect::from_center_size(pos2(x, middle), vec2(20.0, 20.0));
    let tile = square(rect.left() + EDGE + 10.0);
    let lead = &data.records[group.lead];
    let name = services::shown(language, lead);
    let color = services::color(lead, Palette::workspace(ui));
    services::paint_tile(ui, tile, &lead.provider, name, color);

    let place = square(rect.right() - 18.0);
    let id = ui.make_persistent_id((&group.key, "add"));
    let add = ui.interact(place, id, Sense::click());
    let label = language.fill("Add a {service} account", &[("service", &name)]);
    add.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
    let lit = add.hovered() || add.has_focus();
    let (line, ink) = if outlined(&add) {
        (look.accent, look.text)
    } else if lit {
        (look.line(0.238), look.text)
    } else {
        (look.line(0.138), look.muted)
    };
    let outline = Stroke::new(1.0, line);
    ui.painter()
        .rect_stroke(place, 6, outline, StrokeKind::Inside);
    paint(ui.painter(), icons::PLUS, place.shrink(4.5), ink);

    let mut facts = count.to_string();
    // Also without a rate, when the total isn't a number.
    if group.monthly != 0.0 {
        let total = monthly_total(language, data.key.frame.rates, group.monthly);
        facts = format!("{facts} · {total} / {}", language.phrase("mo"));
    }
    let right = pos2(place.left() - 8.0, middle);
    let start = cards::ending(ui, right, &facts, font(ui, 9.0), look.muted);
    let at = pos2(tile.right() + 8.0, middle);
    let width = start - 8.0 - at.x;
    let title = bold_font(ui, 11.0);
    drawer::text(ui, at, Align2::LEFT_CENTER, name, title, look.text, width);
    let spoken = rect.with_max_x(place.left());
    let id = format!("{} total", group.key);
    cards::describe(ui, spoken, &id, &format!("{name} {facts}"));
    add.on_hover_text(label).clicked()
}

/// One plan or top-up record. `state` says whether a line parts it from the row above, whether its
/// form is open, whether leaving that takes a second click, and whether it ends the card.
fn row(
    ui: &mut Ui,
    data: Data<'_>,
    group: &Group,
    member: &Member,
    [line, editing, asks, last]: [bool; 4],
) -> bool {
    let look = Look::of(ui);
    let record = &data.records[member.record];
    let text = settings_text(ui, data, group, member);
    let own = limit_settings::account_label(ui.ctx(), record.note.trim()).into_owned();
    let lost = services::needs_account(record, data.accounts);
    let lost = lost.then(|| phrase(ui, "Account not found · needs re-linking"));
    let caution = Palette::workspace(ui).caution();
    let more = [
        (own.as_str(), look.muted),
        (lost.unwrap_or_default(), caution),
    ];
    let more = more.into_iter().filter(|(text, _)| !text.is_empty());
    let more: Vec<_> = more.collect();

    let height = ROW + MORE * more.len() as f32;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, height)));
    let id = ui.make_persistent_id(&record.id);
    let row = ui.interact(rect, id, Sense::click());
    let service = services::shown(desktop_locale::language(ui), record);
    let name = format!("{service} · {}", text.title);
    let label = fill(ui, "Edit {record}", &[("record", &name)]);
    let mut parts = vec![label.as_str()];
    parts.extend(text.tags.iter().map(String::as_str));
    parts.extend([&*text.detail, &text.price, &text.unit]);
    let label = match asks {
        true => phrase(ui, DISCARD).to_owned(),
        false => parts.join(" "),
    };
    row.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label.trim_end()));
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_expanded(editing));
    let corner = if last { CORNER } else { 0 };
    let corners = CornerRadius {
        sw: corner,
        se: corner,
        ..CornerRadius::ZERO
    };
    let painter = ui.painter();
    if editing || row.hovered() {
        let shade = look.overlay(if editing { 0.05 } else { 0.03 });
        painter.rect_filled(rect, corners, shade);
    }
    let inside = rect.shrink2(vec2(EDGE, 0.0));
    if line {
        let line = Stroke::new(1.0, look.line(0.08));
        painter.hline(inside.x_range(), rect.top(), line);
    }
    if outlined(&row) {
        let line = Stroke::new(1.5, look.accent);
        painter.rect_stroke(rect.shrink(1.0), corners, line, StrokeKind::Inside);
    }

    let mut area = inside;
    area.set_height(scaled(ui, ROW));
    let mut right = area.right_center();
    if asks {
        let error = Palette::workspace(ui).error;
        right.x = cards::ending(ui, right, phrase(ui, DISCARD), bold_font(ui, 11.0), error);
    } else {
        right.x = cards::ending(ui, right, &text.unit, font(ui, 9.0), look.muted);
        right.x -= if text.unit.is_empty() { 0.0 } else { 3.0 };
        right.x = cards::ending(ui, right, &text.price, bold_font(ui, 11.0), look.text);
    }
    area.max.x = (right.x - 8.0).max(area.left());
    ui.scope(|ui| {
        if matches!(member.status, Status::Ended | Status::Scheduled) {
            ui.multiply_opacity(0.5);
        }
        let detail = (text.detail.as_str(), look.muted);
        cards::caption_in(ui, area, &text.title, &text.tags, detail, [11.0, 9.0]);
        for (index, (text, color)) in more.iter().enumerate() {
            let y = area.bottom() + scaled(ui, MORE * index as f32 - 1.0);
            let (at, small) = (pos2(area.left(), y), font(ui, 9.0));
            drawer::text(
                ui,
                at,
                Align2::LEFT_CENTER,
                text,
                small,
                *color,
                inside.width(),
            );
        }
    });
    row.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A row in Settings, as in "Personal" over "Plus · renews Mar 31" beside "$20 / mo". The heading
/// above it already names the service.
fn settings_text(ui: &Ui, data: Data<'_>, group: &Group, member: &Member) -> RowText {
    let language = desktop_locale::language(ui);
    let (record, status, today) = (&data.records[member.record], member.status, data.key.today);
    let mut text = cards::row_text(ui, data, group, member.record, status);
    let on = |text: &str, day| language.fill(text, &[("date", &language.named_date(day, today))]);
    let mut parts = Vec::new();
    // The plan stands with the dates here, not beside the name.
    let terms = record
        .current(today)
        .map_or(&record.terms, |plan| &plan.terms);
    let plan = limit_settings::account_label(ui.ctx(), &terms.plan_name);
    if text.tags.first().is_some_and(|tag| *tag == plan) {
        parts.push(text.tags.remove(0));
    }
    if status == Status::TopUp {
        let month = record.topped_up_in_month(today);
        let month = currency::spoken_price(language, &record.terms.currency, month);
        parts.push(language.fill("{total} this month", &[("total", &month)]));
        parts.extend(
            record
                .last_top_up()
                .map(|entry| on("last {date}", entry.date)),
        );
        text.unit.clear();
    }
    parts.extend(cards::plan_date(language, record, today));
    if record.plans().len() > 1 {
        parts.push(language.fill("{count} plans", &[("count", &record.plans().len())]));
    }
    let state = match status {
        Status::Ended => Some(language.phrase("Ended")),
        Status::Scheduled => Some(language.text(Text::PlanScheduled)),
        _ => None,
    };
    text.tags.splice(0..0, state.map(ToOwned::to_owned));
    text.detail = parts.join(" · ");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::collection_settings::tests::frame as draw;
    use crate::windows::subscriptions::tests::{day, period, record, shared, top_ups};
    use serde_json::json;

    /// The rows of these records on February 10, 2026.
    fn text(records: Vec<Value>, masked: bool) -> Vec<(String, String, String)> {
        let root = tempfile::tempdir().unwrap();
        let mut billing = Billing::open(root.path());
        billing.document.subscriptions = records.into_iter().map(record).collect();
        billing.replay_day = Some(day("2026-02-10"));
        let rates = currency::Settings::open(root.path()).billing_rates();
        let frame = billing.frame(day("2026-02-10"), rates, None, None);
        let held = billing.overview(&Context::default(), frame);
        draw(None, |ui| {
            if masked {
                limit_settings::tests::mask(ui.ctx());
            }
            let data = billing.data(&held);
            let groups = held.1.groups.iter();
            let rows = groups.flat_map(|group| group.records.iter().map(move |row| (group, row)));
            rows.map(|(group, member)| {
                let text = settings_text(ui, data, group, member);
                let left = [&[text.title][..], &text.tags].concat().join(" | ");
                let price = format!("{} {}", text.price, text.unit);
                (left, text.detail, price.trim_end().to_owned())
            })
            .collect()
        })
    }

    #[test]
    fn a_row_shows_the_account_the_plan_the_price_and_the_next_date() {
        let mut value = shared("a", "codex", json!([period("p", "2026-01-31", 2000)]));
        value["customAccountName"] = json!("first.last@example.com");
        let row = |value: &Value, masked| text(vec![value.clone()], masked).remove(0);
        let (left, detail, price) = row(&value, false);
        assert_eq!(left, "first.last@example.com | Not bound");
        assert_eq!((&*detail, &*price), ("renews Feb 28", "$20 / mo"));
        let terms = &mut value["periods"][0];
        terms["planName"] = json!("Plus");
        terms["intervalCount"] = json!(3);
        terms["autoRenew"] = json!(false);
        let (left, detail, price) = row(&value, true);
        assert_eq!(left, "f***t@example.com | Not bound");
        assert_eq!((&*detail, &*price), ("Plus · ends Apr 30", "$20 / 3 mo"));
        // The plan names a record without an account.
        value["customAccountName"] = json!("");
        assert_eq!(row(&value, false).0, "Plus | Not bound");
        let mut line = |renews: bool, start: &str, end: &str| {
            let plan = &mut value["periods"][0];
            plan["autoRenew"] = json!(renews);
            plan["startDate"] = json!(start);
            plan["endDate"] = json!(end);
            let (left, detail, _) = row(&value, false);
            (left, detail)
        };
        // The end date counts, whether or not the plan was renewing.
        assert_eq!(line(true, "2025-12-31", "2026-03-20").1, "ends Mar 20");
        let (left, detail) = line(true, "2025-12-31", "2026-02-01");
        assert_eq!(left, "Plus | Ended | Not bound");
        assert_eq!(detail, "Ended Feb 1");
        let (left, detail) = line(true, "2026-02-20", "2026-05-20");
        assert_eq!(left, "Plus | Scheduled | Not bound");
        assert_eq!(detail, "Starts Feb 20");
    }

    #[test]
    fn a_ledger_shows_its_month_and_last_payment() {
        let entries = json!([{"id": "t1", "date": "2026-02-01", "amountMinor": 550},
                             {"id": "t0", "date": "2026-01-01", "amountMinor": 500}]);
        let ledger = top_ups("a", "deepseek", entries);
        let (left, detail, price) = text(vec![ledger], false).remove(0);
        assert!(left.starts_with("Top-ups"), "{left}");
        assert_eq!(detail, "$5.50 this month · last Feb 1");
        assert_eq!(price, "$10.50");
    }

    #[test]
    fn plans_stand_under_their_service_and_ended_ones_wait_for_the_button() {
        let root = tempfile::tempdir().unwrap();
        let mut billing = Billing::open(root.path());
        billing.replay_day = Some(day("2026-02-10"));
        let mut ended = shared("c", "codex", json!([period("p", "2025-01-31", 700)]));
        ended["periods"][0]["endDate"] = json!("2025-02-28");
        let plan = |id, service| shared(id, service, json!([period("p", "2026-01-31", 2000)]));
        let records = [plan("a", "codex"), plan("b", "claude"), ended];
        billing.document.subscriptions = records.into_iter().map(record).collect();
        let rates = currency::Settings::open(root.path()).billing_rates();
        let show = |billing: &mut Billing, name: Option<&str>| {
            draw(name, |ui| billing.settings_ui(ui, rates));
        };
        // What a screen reader finds in the list, from top to bottom.
        let read = |billing: &mut Billing| {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                billing.settings_ui(ui, rates);
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let names = tree.nodes.iter().filter_map(|(_, node)| {
                let name = node.value().or(node.label())?;
                let place = node.bounds()?.y0;
                let listed = ["Codex ", "Claude ", "Edit "];
                let listed = listed.iter().any(|start| name.starts_with(start));
                listed.then(|| (place, name.to_owned()))
            });
            let mut names: Vec<_> = names.collect();
            names.sort_by(|a, b| a.0.total_cmp(&b.0));
            names.into_iter().map(|(_, name)| name).collect::<Vec<_>>()
        };
        let claude = "Edit Claude · Unnamed plan Not bound renews Feb 28 $20 / mo";
        let codex = "Edit Codex · Unnamed plan Not bound renews Feb 28 $20 / mo";
        let (one, two) = ("Claude 1 · $20.00 / mo", "Codex 1 · $20.00 / mo");
        assert_eq!(read(&mut billing), [one, claude, two, codex]);
        show(&mut billing, Some("Ended 1"));
        let ended = "Edit Codex · Unnamed plan Ended Not bound Ended Feb 28, 2025 $7 / mo";
        let two = "Codex 2 · $20.00 / mo";
        assert_eq!(read(&mut billing), [one, claude, two, codex, ended]);
        // The button of a service starts a record for it.
        show(&mut billing, Some("Add a Codex account"));
        let editor = billing.editor.as_ref().unwrap();
        assert!(editor.saved.is_none() && editor.step() == Step::Form);
        show(&mut billing, Some("Cancel"));
        assert!(billing.editor.is_none());
        // One plan without a rate leaves no total for its service.
        let mut unknown = plan("c", "codex");
        unknown["periods"][0]["currency"] = json!("XYZ");
        let other = tempfile::tempdir().unwrap();
        let mut billing = Billing::open(other.path());
        billing.document.subscriptions = vec![record(unknown), record(plan("d", "codex"))];
        assert_eq!(read(&mut billing)[0], "Codex 2 · Unavailable / mo");
    }
}

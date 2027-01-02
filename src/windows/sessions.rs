use super::appearance::Palette;
use super::currency;
use super::dashboard_drawer::Mark as DeviceMark;
use super::display_options::{Options, list_mark};
use super::model_settings::{Aliases, Settings as ModelSettings, label as model_label};
use super::page_header::{Headline, action_button};
use super::session_settings;
use super::{
    Period, SessionView, detail_tokens, device_icons, home, motion, overflow_text,
    scroll_offset_for_row,
};
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::rows::{self, Side};
use crate::desktop_look::{
    Look, icons,
    marks::{self, Mark},
};
use crate::desktop_ui::Compact;
use crate::device_kind::Kind;
use crate::session_activity::{Context, PromptCache, Setup, State};
use crate::session_history::{
    GroupKind, IndexedSession, Owner, SessionGroup, SessionIndex, SessionRange, SessionTotals,
    local_time,
};
use crate::transcripts::{Turn, Turns, is_conversation_uuid, process_tool, transcript_id};
use crate::usage::{ClaudeProcessSession, HomeSession, Session, Tokens, Tool, WorkReport};
use chrono::{DateTime, Local, NaiveDate, Utc};
use eframe::egui::{self, RichText, Ui};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

mod prompt_rows;
pub(super) use prompt_rows::PromptRows;
use prompt_rows::{ReplyPricing, Row as DetailRow};

impl SessionView {
    pub(super) fn in_details(&self) -> bool {
        self.selected.is_some() || self.selected_claude_process.is_some() || self.group.is_some()
    }

    /// Takes in what the other devices share for the range, or leaves them out again.
    pub(super) fn join(
        &mut self,
        work: Option<Arc<WorkReport>>,
        titles: bool,
        device: impl Fn(&str) -> Option<(String, Kind)>,
    ) {
        let range = self.range;
        let same = |held: &(Arc<WorkReport>, SessionRange, _)| {
            let work = work.as_ref();
            work.is_some_and(|work| Arc::ptr_eq(&held.0, work)) && held.1 == range
        };
        if self.index.is_none() || self.joined.as_ref().map_or(work.is_none(), same) {
            return;
        }
        let Some(index) = &mut self.index else { return };
        let mut owners = BTreeMap::new();
        let rows = work.iter().flat_map(|work| work.device_sessions());
        index.set_devices(rows.map(|(session, mut source, id)| {
            if !titles {
                source.title = None;
            }
            let owner = owners.entry(Arc::clone(id)).or_insert_with(|| {
                let (name, kind) = device(id).unwrap_or_else(|| (id.to_string(), Kind::default()));
                Arc::new(Owner {
                    id: id.to_string(),
                    name,
                    kind,
                    range,
                })
            });
            (session, source, Arc::clone(owner))
        }));
        self.joined = work.map(|work| {
            let live = work.home_sessions(usize::MAX);
            (work, range, live.into())
        });
        // The own rows keep their places, and the others can be new ones.
        if self
            .selected
            .is_some_and(|place| index.rows.get(place).is_none_or(|row| row.owner.is_some()))
        {
            self.selected = None;
        }
        self.live = None;
        self.together = None;
        self.period = None;
        self.filtered_day = None;
    }

    /// Finds the rows with live activity, once for each new set of either.
    fn match_live(&mut self, recent: &Arc<[HomeSession]>) {
        let others = self.joined.as_ref().map(|(.., others)| others);
        let recent = match others.filter(|others| !others.is_empty()) {
            None => Arc::clone(recent),
            Some(others) => {
                let known = |[own, away, _]: &&[Arc<_>; 3]| {
                    Arc::ptr_eq(own, recent) && Arc::ptr_eq(away, others)
                };
                match self.together.as_ref().filter(known) {
                    Some([.., all]) => Arc::clone(all),
                    None => {
                        let all: Arc<_> = recent.iter().chain(others.iter()).cloned().collect();
                        let held = [recent, others, &all].map(Arc::clone);
                        self.together = Some(held);
                        all
                    }
                }
            }
        };
        let recent = &recent;
        let known = |(source, _): &(Arc<_>, _)| Arc::ptr_eq(source, recent);
        if self.live.as_ref().is_some_and(known) {
            return;
        }
        let items: BTreeMap<_, _> = recent
            .iter()
            .enumerate()
            .map(|(item, row)| ((row.key.0, row.key.1.as_str()), item))
            .collect();
        let rows = self.index.iter().flat_map(|index| &index.rows).enumerate();
        let live = rows
            .filter(|(_, row)| !row.is_retained())
            .filter_map(|(position, row)| {
                let key = (row.session.tool, row.session.id.as_str());
                Some((position, *items.get(&key)?))
            })
            .collect();
        self.live = Some((recent.clone(), live));
    }

    fn session_live(&self, position: usize, now: DateTime<Utc>) -> (RowLive<'_>, Option<Duration>) {
        let item = self
            .live
            .as_ref()
            .and_then(|(source, rows)| source.get(*rows.get(&position)?));
        let mut live = item.map(|item| RowLive::of(item, now)).unwrap_or_default();
        let session = self
            .index
            .as_ref()
            .map(|index| &index.rows[position].session);
        let lease = session
            .filter(|session| session.tool == process_tool(&session.id))
            .and_then(|session| self.claude_processes.get(&session.id))
            .and_then(|process| process.state(now.timestamp_millis()));
        if let Some(state) = lease {
            live.state = state;
            live.context = live.context.filter(|_| state != State::Idle);
        }
        (live, item.and_then(|item| item.changes_after(now)))
    }

    /// The live state of a list row, and when it next changes by itself.
    fn row_live(
        &self,
        position: usize,
        group: Option<&SessionGroup>,
        now: DateTime<Utc>,
    ) -> (RowLive<'_>, Option<Duration>) {
        if self.range == SessionRange::Yesterday {
            return Default::default();
        }
        let Some(group) = group else {
            return self.session_live(position, now);
        };
        if group.kind != GroupKind::Subagents {
            return Default::default();
        }
        let (mut live, mut changes) = self.session_live(position, now);
        for &member in &group.members[1..] {
            let (other, other_changes) = self.session_live(member, now);
            changes = changes.into_iter().chain(other_changes).min();
            if other.state == State::Running || live.state == State::Idle {
                live.state = other.state;
            }
        }
        (live, changes)
    }

    fn group_at(&self, position: usize) -> Option<&SessionGroup> {
        self.period.as_ref()?.2.groups.get(&position)
    }

    /// The row that stands for the open group, which a refresh can move or remove.
    fn open_group(&self) -> Option<usize> {
        let (kind, tool, id) = self.group.as_ref()?;
        let rows = &self.index.as_ref()?.rows;
        self.period
            .as_ref()?
            .2
            .groups
            .iter()
            .find(|(head, group)| {
                let session = &rows[**head].session;
                group.kind == *kind
                    && (*kind != GroupKind::Subagents
                        || (session.tool == *tool && session.id == *id))
            })
            .map(|(head, _)| *head)
    }

    pub(super) fn set_claude_processes(
        &mut self,
        processes: BTreeMap<String, ClaudeProcessSession>,
    ) {
        let keys_changed = processes.keys().ne(self.claude_processes.keys());
        self.claude_processes = processes;
        if keys_changed {
            self.match_claude_processes();
        }
    }

    pub(super) fn match_claude_processes(&mut self) {
        self.claude_positions.clear();
        if !self.claude_processes.is_empty()
            && let Some(index) = &self.index
        {
            for (position, row) in index.rows.iter().enumerate() {
                if row.session.tool == process_tool(&row.session.id)
                    && self.claude_processes.contains_key(&row.session.id)
                {
                    self.claude_positions
                        .insert(row.session.id.clone(), position);
                }
            }
        }
    }

    fn pending_claude(
        &self,
        today: NaiveDate,
        now_ms: i64,
    ) -> impl Iterator<Item = (&str, &ClaudeProcessSession, State)> {
        let has_today = self.range != SessionRange::Yesterday;
        self.claude_processes
            .iter()
            .filter_map(move |(id, process)| {
                let state = process.state(now_ms)?;
                if !has_today || state == State::Idle {
                    return None;
                }
                let covered = self.claude_positions.get(id).is_some_and(|&position| {
                    self.index.as_ref().is_some_and(|index| {
                        index.rows[position].coverage(self.range, today).is_some()
                    })
                });
                (!covered).then_some((id.as_str(), process, state))
            })
    }

    pub(super) fn tool_filters(&mut self, ui: &mut Ui) {
        let now = Local::now();
        let today = self.today(now.date_naive());
        self.sync_period(today, now.timestamp_millis());
        if self.in_details() {
            return;
        }
        let Some((_, _, period)) = &self.period else {
            return;
        };
        let pending: Vec<_> = self
            .pending_claude(today, now.timestamp_millis())
            .map(|(id, ..)| process_tool(id))
            .collect();
        let mut available: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|tool| period.tools[tool.index()].is_some() || pending.contains(tool))
            .collect();
        if available.len() < 2 {
            return;
        }
        available.sort_by_key(|tool| (*tool != Tool::Claude, tool.index()));
        ui.scope(|ui| {
            const GAP: f32 = 2.0;
            const SIZE: egui::Vec2 = egui::vec2(26.0, 28.0);
            let look = Look::of(ui);
            let everything = desktop_locale::text(ui, Text::DashboardAttributionAll);
            let all = egui::WidgetText::from(
                RichText::new(everything)
                    .size(egui::TextStyle::Body.resolve(ui.style()).size / 1.1)
                    .color(egui::Color32::PLACEHOLDER),
            )
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            let first = (all.size().x + 8.0).max(SIZE.x);
            let width = first + (SIZE.x + GAP) * available.len() as f32;
            ui.spacing_mut().item_spacing = egui::Vec2::splat(GAP);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(((ui.available_width() - width) * 0.5).max(0.0));
                for tool in std::iter::once(None).chain(available.into_iter().map(Some)) {
                    let selected = self.tool == tool;
                    let size = tool.map_or(egui::vec2(first, SIZE.y), |_| SIZE);
                    let (rect, button) = ui.allocate_exact_size(size, egui::Sense::click());
                    let name = tool.map_or(everything, Tool::name);
                    button.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, selected, name)
                    });
                    let color = if selected {
                        look.accent
                    } else if button.hovered() {
                        look.text
                    } else {
                        look.muted
                    };
                    if let Some(tool) = tool {
                        marks::paint(ui, Mark::Tool(tool), rect.center(), 13.0, color);
                    } else {
                        let at = egui::Align2::CENTER_CENTER.anchor_size(rect.center(), all.size());
                        ui.painter()
                            .galley_with_override_text_color(at.min, all.clone(), color);
                    }
                    if button.has_focus() {
                        let ring = egui::Stroke::new(2.0, look.accent);
                        ui.painter()
                            .rect_stroke(rect, 4, ring, egui::StrokeKind::Inside);
                    }
                    if button.clicked() {
                        self.tool = tool.filter(|_| !selected);
                        self.invalidate_results();
                    }
                    if tool.is_some() {
                        button.on_hover_text(name);
                    }
                }
            });
        });
        ui.add_space(6.0);
    }

    fn invalidate_results(&mut self) {
        self.filtered_day = None;
        self.reset_scroll = true;
    }

    pub(super) fn selected_period(&self) -> Period {
        match self.range {
            SessionRange::Today => Period::Today,
            SessionRange::Yesterday => Period::Yesterday,
            SessionRange::ThisWeek => Period::Week,
            SessionRange::Last7Days => Period::Last7,
            SessionRange::ThisMonth => Period::Month,
            SessionRange::Last30Days => Period::Last30,
            SessionRange::AllDates => Period::AllTime,
        }
    }

    pub(super) fn set_range(&mut self, range: SessionRange) {
        if self.range != range {
            self.range = range;
            self.invalidate_results();
        }
    }

    fn today(&self, now: NaiveDate) -> NaiveDate {
        self.index.as_ref().map_or(now, |index| index.today(now))
    }

    pub(super) fn sync_period(&mut self, today: NaiveDate, now_ms: i64) {
        let today = self.today(today);
        if let Some(index) = &self.index
            && !self
                .period
                .as_ref()
                .is_some_and(|(day, range, _)| *day == today && *range == self.range)
        {
            self.period = Some((today, self.range, index.period(self.range, today)));
        }
        if let (Some(tool), Some((_, _, report))) = (self.tool, &self.period) {
            let pending: Vec<_> = self
                .pending_claude(today, now_ms)
                .map(|(id, ..)| process_tool(id))
                .collect();
            let available =
                |tool: Tool| report.tools[tool.index()].is_some() || pending.contains(&tool);
            if !available(tool)
                || !Tool::ALL
                    .into_iter()
                    .any(|other| other != tool && available(other))
            {
                self.tool = None;
                self.invalidate_results();
            }
        }
    }

    /// The total and estimated cost of the sessions in the selected range.
    pub(super) fn headline(&self, today: NaiveDate) -> Option<Headline> {
        let (day, range, report) = self.period.as_ref()?;
        let total = &report.total;
        let known = total.has_known_usage || !total.has_missing_usage;
        (*day == today && *range == self.range).then_some(Headline {
            tokens: known.then_some(total.tokens),
            cost: Ok((total.cost_usd, total.unpriced)),
            devices: Default::default(),
        })
    }

    /// The order and search buttons beside the total.
    pub(super) fn actions(&mut self, ui: &mut Ui) {
        if self.in_details() {
            return;
        }
        let cleared = self.search.button(ui, "Search sessions");
        let label = phrase(
            ui,
            if self.by_tokens {
                "Most tokens"
            } else {
                "Newest"
            },
        );
        let sort = action_button(ui, icons::SORT, Some(label), label, false);
        if sort.clicked() {
            self.by_tokens = !self.by_tokens;
        }
        if cleared || sort.clicked() {
            self.invalidate_results();
        }
    }

    fn search_controls(&mut self, ui: &mut Ui) {
        if self
            .search
            .input(ui, "Search sessions", "session-search-input")
        {
            self.invalidate_results();
        }
        if let Some(error) = self.error {
            ui.label(phrase(ui, error));
            if self.index.is_some() {
                let palette = Palette::workspace(ui);
                ui.label(
                    RichText::new(phrase(ui, "Showing the last session results."))
                        .color(palette.secondary),
                );
            }
        } else if self.loading {
            let status = if self.index.is_some() {
                "Refreshing session history…"
            } else {
                "Reading session history…"
            };
            ui.label(phrase(ui, status));
        }
    }

    pub(super) fn results_ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        models: &ModelSettings,
        currency: currency::Display,
        recent: &Arc<[HomeSession]>,
    ) -> Option<usize> {
        let now_ms = Utc::now().timestamp_millis();
        let today = self.today(today);
        self.sync_period(today, now_ms);
        self.match_live(recent);
        if self.group.is_some() && self.open_group().is_none() {
            self.group = None;
        }
        if let Some(id) = &self.selected_claude_process {
            let recorded = self.index.as_ref().and_then(|index| {
                index.rows.iter().position(|row| {
                    row.session.tool == process_tool(id)
                        && row.session.id == *id
                        && row.coverage(self.range, today).is_some()
                })
            });
            if let Some(position) = recorded {
                self.selected = Some(position);
                self.selected_claude_process = None;
                self.prompts = PromptRows::default();
                self.focus_details = true;
            } else {
                self.claude_process_detail(ui, now_ms);
                return None;
            }
        }
        if !self.in_details() {
            self.search_controls(ui);
            let total = self.period.as_ref().map(|(_, _, report)| report.total);
            if total.is_some_and(|total| total.has_missing_usage) {
                ui.small(phrase(ui, "Some sessions have unavailable usage."));
            }
        }
        if !self.in_details()
            && let Some((_, _, report)) = &self.period
            && let Some(tool) = self.tool
            && let Some(selected) = report.tools[tool.index()]
        {
            ui.add_space(4.0);
            // Usage without a session counts too.
            let more = self
                .tool_usage
                .filter(|[all, _]| all.tokens >= selected.tokens);
            let [selected, total] = more.unwrap_or([selected, report.total]);
            ui.scope(|ui| tool_subtotal(ui, tool, selected, total, currency));
        }
        if self.home_target_missing {
            ui.small(phrase(
                ui,
                "The session selected on Home is no longer available.",
            ));
        }
        let index = self.index.as_ref()?;
        if index.retained_limited {
            ui.small(phrase(
                ui,
                "Only part of the retained session archive is shown.",
            ));
        }
        let scope = (self.range, today);
        let changed = self.filtered_day != Some(today);
        if changed {
            if !self.reset_scroll
                && self.selected.is_none()
                && let Some((id, tool, session)) = &self.focused_result
                && ui.memory(|memory| memory.has_focus(*id))
            {
                self.focus_result = Some((*tool, session.clone()));
            }
            let found = index.search(
                &self.search.query,
                self.tool,
                self.range,
                today,
                &models.aliases,
            );
            let groups = self.period.as_ref().map(|(_, _, report)| &report.groups);
            self.matches = match &self.period {
                Some((_, _, report)) => report.list_rows(found),
                None => found,
            };
            let usage = |position| list_usage(index, groups, scope, position);
            self.matches.sort_unstable_by(|&left, &right| {
                let (left_day, left_tokens, left_usage) = usage(left);
                let (right_day, right_tokens, right_usage) = usage(right);
                let tokens = right_tokens.cmp(&left_tokens);
                let time =
                    (right_day, right_usage.seen_ms()).cmp(&(left_day, left_usage.seen_ms()));
                (if self.by_tokens {
                    tokens.then(time)
                } else {
                    time.then(tokens)
                })
                .then_with(|| {
                    let cost = |usage: &Session| usage.local_cost.usd;
                    cost(right_usage).total_cmp(&cost(left_usage))
                })
                .then_with(|| index.rows[left].title.cmp(&index.rows[right].title))
                .then_with(|| {
                    let left = (left_usage.tool, &left_usage.id);
                    left.cmp(&(right_usage.tool, &right_usage.id))
                })
            });
            self.max_tokens = self
                .matches
                .iter()
                .map(|&position| usage(position))
                .filter(|(_, _, usage)| usage.usage_available())
                .map(|(_, tokens, _)| tokens)
                .max()
                .unwrap_or(0);
            self.id_rows = (0..self.matches.len())
                .flat_map(|place| {
                    let position = self.matches[place];
                    let grouped = groups.is_some_and(|groups| groups.contains_key(&position));
                    std::iter::repeat_n(place, more_lines(&index.rows[position], grouped))
                })
                .collect();
            self.filtered_day = Some(today);
        }
        if std::mem::take(&mut self.select_first)
            && let Some(&position) = self.matches.first()
        {
            self.selected = Some(position);
            self.prompts = PromptRows::default();
            self.prompts.open_on_load = true;
            self.focus_details = true;
        }
        let count = if let Some(position) = self.selected {
            self.detail(ui, position, models, currency, scope);
            self.matches.len()
        } else if let Some(head) = self.open_group() {
            self.group_page(ui, head, &models.aliases, currency, scope);
            self.matches.len()
        } else {
            self.list(ui, &models.aliases, currency, scope)
        };
        let count_changed = self.presented_count.replace(count) != Some(count);
        (changed || count_changed).then_some(count)
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        aliases: &Aliases,
        currency: currency::Display,
        scope: (SessionRange, NaiveDate),
    ) -> usize {
        let index = self.index.as_ref().expect("session list has an index");
        let groups = self.period.as_ref().map(|(_, _, report)| &report.groups);
        let palette = Palette::workspace(ui);
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let query = self.search.query.trim();
        let mut pending = Vec::new();
        if !self.claude_processes.is_empty() {
            let lowercase = query.to_lowercase();
            let language = desktop_locale::language(ui);
            for (id, process, state) in self.pending_claude(scope.1, now_ms) {
                let tool = process_tool(id);
                if self.tool.is_some_and(|only| only != tool) {
                    continue;
                }
                let title = home::session_rows::claude_process_title(
                    language,
                    id,
                    process.source.title.as_deref(),
                );
                if lowercase.is_empty() || {
                    let visible_id = transcript_id(tool, id);
                    let visible_id = Some(visible_id).filter(|id| is_conversation_uuid(id));
                    let visible_id = visible_id.unwrap_or_default();
                    let searchable =
                        format!("{title} {} {visible_id} {}", tool.search_name(), scope.1)
                            .to_lowercase();
                    lowercase
                        .split_whitespace()
                        .all(|term| searchable.contains(term))
                } {
                    pending.push((id.to_owned(), title, state, process.since_ms));
                }
            }
        }
        pending.sort_unstable_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
        let pending: Vec<_> = pending
            .into_iter()
            .enumerate()
            .map(|(offset, (id, title, state, since))| {
                let position = if self.by_tokens {
                    self.matches.len()
                } else {
                    self.matches.partition_point(|&i| {
                        let (day, _, usage) = list_usage(index, groups, scope, i);
                        (day, usage.seen_ms()) >= (Some(scope.1), Some(since))
                    })
                };
                (position + offset, id, title, state)
            })
            .collect();
        let count = self.matches.len() + pending.len();
        if scope.0 != SessionRange::Yesterday
            && let Some(expiry) = self
                .claude_processes
                .values()
                .filter_map(|process| process.expires_after(now_ms))
                .min()
        {
            ui.ctx().request_repaint_after(expiry);
        }
        if index.more_titles && !self.loading {
            ui.label(phrase(ui, "Reading saved session titles…"));
        }
        if count == 0 && !query.is_empty() {
            let language = desktop_locale::language(ui);
            let message = language
                .text(Text::NoSessionsMatch)
                .replace("{query}", query);
            ui.small(RichText::new(message).color(palette.secondary));
            if ui.small_button(language.text(Text::ClearSearch)).clicked() {
                self.search.query.clear();
                self.search.focus = true;
                self.filtered_day = None;
                ui.ctx().request_repaint();
            }
        } else if count == 0 {
            let label = phrase(ui, "No sessions in this period");
            ui.small(RichText::new(label).color(palette.secondary));
            super::ghosts::sessions(ui);
        } else if !query.is_empty() {
            // The list shows this itself, so only a screen reader hears the number.
            let count = desktop_locale::language(ui).count(count);
            let label = fill(ui, "Results: {count}", &[("count", &count)]);
            let at = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO);
            let id = ui.make_persistent_id("results");
            ui.interact(at, id, egui::Sense::hover())
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
        }
        let salt = "session-results";
        let mut list = super::page_scroll()
            .id_salt(salt)
            .auto_shrink([false, false]);
        let reset_scroll = std::mem::take(&mut self.reset_scroll);
        let layout = SessionRowLayout::new(ui);
        let order = pending.iter().map(|(position, id, ..)| (*position, id));
        let layout_changed = !order.clone().eq(self
            .pending_layout
            .iter()
            .map(|(position, id)| (*position, id)));
        let mut focus = self.focus_result.take();
        if layout_changed {
            self.pending_layout = order.map(|(position, id)| (position, id.clone())).collect();
            if focus.is_none()
                && !reset_scroll
                && let Some((id, tool, session)) = &self.focused_result
                && ui.memory(|memory| memory.has_focus(*id))
            {
                focus = Some((*tool, session.clone()));
            }
        }
        let focus_position = focus.as_ref().and_then(|(tool, id)| {
            if *tool == process_tool(id)
                && let Some((position, ..)) =
                    pending.iter().find(|(_, pending_id, ..)| pending_id == id)
            {
                return Some(*position);
            }
            let mut position = self.matches.iter().position(|&i| {
                let session = &index.rows[i].session;
                session.tool == *tool && session.id == *id
            })?;
            for (insert, ..) in &pending {
                if *insert > position {
                    break;
                }
                position += 1;
            }
            Some(position)
        });
        let gap = ui.spacing().item_spacing.y;
        let pending_before = |position| pending.partition_point(|(at, ..)| *at < position);
        // A row with an ID or from another device has one more line than the others.
        let row_top = |position: usize| {
            let place = position - pending_before(position);
            let taller = self.id_rows.partition_point(|&row| row < place);
            position as f32 * (layout.height() + gap) + taller as f32 * layout.detail_height
        };
        if let Some(position) = focus_position {
            let height = row_top(position + 1) - row_top(position) - gap;
            if let Some(offset) = scroll_offset_for_row(ui, salt, row_top(position), height) {
                list = list.vertical_scroll_offset(offset);
            }
        } else if reset_scroll {
            list = list.vertical_scroll_offset(0.0);
        }
        let report_activity = std::mem::take(&mut self.report_activity);
        let mut activity = [0; 3];
        let mut activity_tokens = 0_u128;
        let mut unmeasured = [0; 3];
        let mut focused = None;
        let mut opened = None;
        list.show_viewport(ui, |ui, visible| {
            ui.set_height((row_top(count) - gap).max(0.0));
            let first = first_row(count, |position| row_top(position + 1) > visible.top());
            let end = first_row(count, |position| row_top(position) >= visible.bottom());
            let mut area = ui.max_rect();
            area.min.y += row_top(first);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
            let ui = &mut ui;
            for position in first..end {
                let before = pending_before(position);
                if let Some((_, id, title, state)) =
                    pending.get(before).filter(|(at, ..)| *at == position)
                {
                    let response = claude_process_row(ui, &layout, id, title, *state);
                    if report_activity && ui.is_rect_visible(response.rect) {
                        let bucket = state_index(*state);
                        activity[bucket] += 1;
                        unmeasured[bucket] += 1;
                    }
                    if focus_position == Some(position) {
                        response.request_focus();
                    }
                    if response.has_focus()
                        && self
                            .focused_result
                            .as_ref()
                            .is_none_or(|(focused, _, _)| *focused != response.id)
                    {
                        focused = Some((response.id, process_tool(id), id.clone()));
                    }
                    if response.clicked() {
                        let pointer = response.clicked_by(egui::PointerButton::Primary);
                        opened = Some((Opened::Process(id.clone()), !pointer));
                    }
                    continue;
                }
                let i = self.matches[position - before];
                let row = &index.rows[i];
                let group = self.group_at(i);
                let (live, changes) = self.row_live(i, group, now);
                if let Some(changes) = changes {
                    ui.ctx().request_repaint_after(changes);
                }
                let response = session_row(
                    ui,
                    row,
                    &layout,
                    self.max_tokens,
                    aliases,
                    currency,
                    RowView {
                        range: scope.0,
                        today: scope.1,
                        live,
                        group,
                        page: None,
                    },
                );
                if report_activity && ui.is_rect_visible(response.rect) {
                    activity[state_index(live.state)] += 1;
                    let (_, tokens, usage) = list_usage(index, groups, scope, i);
                    if usage.usage_available() {
                        activity_tokens += u128::from(tokens);
                    }
                }
                if focus_position == Some(position) {
                    response.request_focus();
                }
                if response.has_focus()
                    && self
                        .focused_result
                        .as_ref()
                        .is_none_or(|(id, _, _)| *id != response.id)
                {
                    focused = Some((response.id, row.session.tool, row.session.id.clone()));
                }
                if response.clicked() {
                    let target = match group {
                        Some(group) => {
                            Opened::Group((group.kind, row.session.tool, row.session.id.clone()))
                        }
                        None => Opened::Session(i),
                    };
                    let pointer = response.clicked_by(egui::PointerButton::Primary);
                    opened = Some((target, !pointer));
                }
            }
        });
        if focused.is_some() {
            self.focused_result = focused;
        }
        if let Some((target, keyboard)) = opened {
            match target {
                Opened::Process(id) => self.selected_claude_process = Some(id),
                Opened::Group(group) => self.group = Some(group),
                Opened::Session(position) => self.selected = Some(position),
            }
            self.prompts = PromptRows::default();
            self.focus_details = keyboard;
            ui.ctx().request_repaint();
        }
        if report_activity {
            let [idle, running, waiting] = activity;
            let [_, unmeasured_running, unmeasured_waiting] = unmeasured;
            super::emit_benchmark(super::BenchmarkEvent::SessionActivity {
                idle,
                running,
                waiting,
                tokens: activity_tokens,
                unmeasured: unmeasured.iter().sum(),
                unmeasured_running,
                unmeasured_waiting,
            });
        }
        if focus.is_some() && focus_position.is_none() {
            self.search.focus = true;
            ui.ctx().request_repaint();
        }
        count
    }

    fn group_page(
        &mut self,
        ui: &mut Ui,
        head: usize,
        aliases: &Aliases,
        currency: currency::Display,
        scope: (SessionRange, NaiveDate),
    ) {
        let index = self.index.as_ref().expect("a session group has an index");
        let group = self.group_at(head).expect("an open group is in the period");
        let kind = group.kind;
        let palette = Palette::workspace(ui);
        let title = group_title(ui, &index.rows[head], group, aliases);
        let back = session_detail_heading(ui, &title, "Sessions", None);
        let mut opened = None;
        let closed = back.clicked() || escape(ui);
        ui.horizontal(|ui| {
            let count = group.members.len();
            let caption = match kind {
                GroupKind::Subagents => phrase(ui, "Total tokens").to_owned(),
                _ => group_count(ui, kind, count),
            };
            ui.small(RichText::new(caption).color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(price) =
                    session_cost(desktop_locale::language(ui), currency, &group.usage)
                {
                    ui.small(RichText::new(format!(" · {price}")).color(palette.text));
                }
                let mode = detail_tokens::Mode::read(ui);
                let tokens = mode.count(group.tokens, desktop_locale::language(ui));
                mode.label(ui, RichText::new(tokens).small(), |language| {
                    language.count(group.tokens)
                });
            });
        });
        let layout = SessionRowLayout::new(ui);
        let now = Utc::now();
        let max = group
            .members
            .iter()
            .filter_map(|&member| index.rows[member].coverage(scope.0, scope.1))
            .map(|(_, tokens)| tokens)
            .max()
            .unwrap_or(0);
        let focus = &self.focus_result;
        let mut focused = None;
        super::page_scroll()
            .id_salt("session-group")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (place, &member) in group.members.iter().enumerate() {
                    if kind == GroupKind::Subagents && place < 2 {
                        let count = group.members.len() - 1;
                        let heading = match place {
                            0 => phrase(ui, "Main session").to_owned(),
                            _ => format!("{} · {count}", phrase(ui, "Subagent")),
                        };
                        ui.small(RichText::new(heading).color(palette.secondary));
                    }
                    let row = &index.rows[member];
                    let wanted = focus.as_ref().is_some_and(|(tool, id)| {
                        *tool == row.session.tool && *id == row.session.id
                    });
                    let size = egui::vec2(ui.available_width(), layout.height());
                    let area = egui::Rect::from_min_size(ui.cursor().min, size);
                    if !wanted && !ui.is_rect_visible(area) {
                        ui.allocate_space(size);
                        continue;
                    }
                    let (live, changes) = self.row_live(member, None, now);
                    if let Some(changes) = changes {
                        ui.ctx().request_repaint_after(changes);
                    }
                    let view = RowView {
                        range: scope.0,
                        today: scope.1,
                        live,
                        group: None,
                        page: Some(kind),
                    };
                    let response = session_row(ui, row, &layout, max, aliases, currency, view);
                    if wanted {
                        response.request_focus();
                        response.scroll_to_me(None);
                    }
                    if response.has_focus() {
                        focused = Some((response.id, row.session.tool, row.session.id.clone()));
                    }
                    if response.clicked() {
                        opened = Some((member, !response.clicked_by(egui::PointerButton::Primary)));
                    }
                }
            });
        let session = &index.rows[head].session;
        self.focus_result = (closed && !back.clicked_by(egui::PointerButton::Primary))
            .then(|| (session.tool, session.id.clone()));
        if std::mem::take(&mut self.focus_details) {
            back.request_focus();
        }
        if focused.is_some() {
            self.focused_result = focused;
        }
        if closed {
            self.group = None;
            ui.ctx().request_repaint();
        } else if let Some((member, keyboard)) = opened {
            self.selected = Some(member);
            self.prompts = PromptRows::default();
            self.focus_details = keyboard;
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn live_claude_detail(&self, now_ms: i64) -> Option<&ClaudeProcessSession> {
        let process = self
            .claude_processes
            .get(self.selected_claude_process.as_ref()?)?;
        matches!(process.state(now_ms), Some(State::Running | State::Waiting)).then_some(process)
    }

    fn claude_process_detail(&mut self, ui: &mut Ui, now_ms: i64) {
        let Some(id) = &self.selected_claude_process else {
            return;
        };
        let title = self
            .live_claude_detail(now_ms)
            .and_then(|process| process.source.title.as_deref());
        let language = desktop_locale::language(ui);
        let title = home::session_rows::claude_process_title(language, id, title);
        let back = session_detail_heading(ui, &title, "Sessions", None);
        if std::mem::take(&mut self.focus_details) {
            back.request_focus();
        }
        if back.clicked() || escape(ui) {
            if !back.clicked_by(egui::PointerButton::Primary) {
                self.focus_result = Some((process_tool(id), id.clone()));
            }
            self.selected_claude_process = None;
            ui.ctx().request_repaint();
            return;
        }
        let native = transcript_id(process_tool(id), id);
        if is_conversation_uuid(native) {
            session_id_line(ui, native, Palette::workspace(ui));
        }
        ui.small(phrase(ui, "This device"));
        let process = self.live_claude_detail(now_ms);
        if let Some(process) = process
            && let Some(expiry) = process.expires_after(now_ms)
        {
            ui.ctx().request_repaint_after(expiry);
            if let Some(state) = process.state(now_ms) {
                ui.small(phrase(ui, activity_name(state)));
            }
        }
        ui.label(phrase(ui, "Tokens unavailable until usage is recorded."));
        let source = process.and_then(|process| process.source.transcript.as_ref());
        let status = match (source, self.turns.as_ref()) {
            (None, _) if process.is_some_and(|process| !process.source_search_complete) => {
                "Looking for the local session transcript…"
            }
            (None, _) => "No local session transcript found.",
            (source, _) if source != self.turn_source.as_ref() => {
                "Reading the local session transcript…"
            }
            (_, None) => "Reading the local session transcript…",
            (_, Some(Err(message))) => message,
            (_, Some(Ok(turns))) if !turns.complete => {
                "The local session transcript is incomplete."
            }
            (_, Some(Ok(turns))) if turns.rows.is_empty() => "No recorded replies yet.",
            (_, Some(Ok(_))) => "Waiting for recorded usage to refresh.",
        };
        ui.small(phrase(ui, status));
    }

    fn detail(
        &mut self,
        ui: &mut Ui,
        position: usize,
        models: &ModelSettings,
        currency: currency::Display,
        scope: (SessionRange, NaiveDate),
    ) {
        let index = self.index.as_ref().expect("selected session has an index");
        let row = &index.rows[position];
        let palette = Palette::workspace(ui);
        let turns = self.turns.as_ref().filter(|_| {
            row.transcript.is_some() && self.turn_source.as_ref() == row.transcript.as_ref()
        });
        if let Some(Ok(turns)) = turns
            && !row.is_retained()
        {
            self.prompts
                .prepare(turns, row.usage(scope.0), scope, self.prompts_by_tokens);
        }
        let back_to = self
            .open_group()
            .and_then(|head| Some((head, self.group_at(head)?)))
            .map(|(head, group)| group_title(ui, &index.rows[head], group, &models.aliases));
        let order =
            (!row.is_retained() && matches!(turns, Some(Ok(_))) && !self.prompts.groups.is_empty())
                .then_some(&mut self.prompts_by_tokens);
        let language = desktop_locale::language(ui);
        let title = session_title(language, row, scope.0, &models.aliases);
        // The lines above the turns are only as high as their text.
        let spacing = (ui.spacing().item_spacing.y, ui.spacing().interact_size.y);
        ui.spacing_mut().item_spacing.y = 7.0;
        ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Body);
        let back =
            session_detail_heading(ui, &title, back_to.as_deref().unwrap_or("Sessions"), order);
        if std::mem::take(&mut self.focus_details) {
            back.request_focus();
        }
        if back.clicked() || escape(ui) {
            if !back.clicked_by(egui::PointerButton::Primary) {
                self.focus_result = Some((row.session.tool, row.session.id.clone()));
            }
            self.selected = None;
            self.prompts = PromptRows::default();
            ui.ctx().request_repaint();
            return;
        }
        let canonical = turns
            .and_then(|turns| turns.as_ref().ok())
            .and_then(|turns| turns.canonical_session_id.as_deref());
        if let Some(id) = session_detail_id(row.session.tool, &row.session.id, canonical) {
            session_id_line(ui, &id, palette);
        }
        ui.horizontal(|ui| {
            let mut place = phrase(ui, "This device").to_owned();
            if row.session.metadata.kept {
                let _ = write!(place, " · {}", phrase(ui, "Archived"));
            }
            ui.small(RichText::new(place).color(palette.secondary));
            if row.is_retained() {
                return;
            }
            let usage = row.usage(scope.0).0;
            let model = model_text(language, usage, &row.setup, &models.aliases);
            let time = compact_activity(usage, scope.1);
            let note = [Some(model).filter(|model| !model.is_empty()), time];
            let note = note.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let note = RichText::new(note).small().color(palette.secondary);
                ui.add(egui::Label::new(note).truncate());
            });
        });
        (
            ui.spacing_mut().item_spacing.y,
            ui.spacing_mut().interact_size.y,
        ) = spacing;
        if row.is_retained() {
            if let Some((day, tokens)) = row.coverage(scope.0, scope.1) {
                if let Some(day) = day {
                    ui.small(day.to_string());
                }
                let caption = phrase(ui, "retained tokens in this range");
                detail_tokens::range_total(ui, tokens, caption, false);
            } else {
                ui.small(phrase(ui, "No retained usage in this date range."));
            }
            ui.small(phrase(
                ui,
                "Cost, token categories, and replies are unavailable for retained usage.",
            ));
            return;
        }
        let (tokens, measured, unavailable) = if let Some(Ok(turns)) = turns {
            self.prompts
                .prepare(turns, row.usage(scope.0), scope, self.prompts_by_tokens);
            self.prompts.groups.iter().fold(
                (0, false, false),
                |(total, measured, unavailable), group| {
                    (
                        total + group.tokens,
                        measured || group.measured,
                        unavailable || group.unavailable,
                    )
                },
            )
        } else {
            (0, false, false)
        };
        session_totals_summary(
            ui,
            &row.session,
            &models.aliases,
            palette,
            measured.then_some((tokens, unavailable)),
        );
        match turns {
            Some(Ok(turns)) => {
                if self.prompts.groups.is_empty() {
                    ui.small(phrase(ui, "No activity in this period."));
                } else if !measured {
                    ui.small(phrase(
                        ui,
                        "Per-turn token data is unavailable for this session.",
                    ));
                } else if unavailable {
                    ui.small(phrase(ui, "Partial usage in this date range."));
                }
                show_turns(
                    ui,
                    turns,
                    &row.session,
                    &models.aliases,
                    currency,
                    &mut self.prompts,
                );
            }
            Some(Err(error)) => {
                ui.label(phrase(ui, error));
            }
            None if row.transcript.is_none() => {
                ui.label(phrase(ui, "Transcript not found on this machine."));
            }
            None => {
                ui.label(phrase(ui, "Reading turn usage…"));
            }
        }
    }
}

/// Whether Escape closes the details. Nothing else reacts to it then.
fn escape(ui: &mut Ui) -> bool {
    ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

fn session_detail_heading(
    ui: &mut Ui,
    title: &str,
    back_to: &str,
    order: Option<&mut bool>,
) -> egui::Response {
    let back_id = ui.make_persistent_id("session-detail-back");
    let back = |ui: &mut Ui| {
        ui.scope_builder(egui::UiBuilder::new().scope_id(back_id), |ui| {
            let name = fill(
                ui,
                "{title} — Back to {destination}",
                &[("title", &title), ("destination", &phrase(ui, back_to))],
            );
            let response = ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("‹ {title}"))
                            .monospace()
                            .size(crate::desktop_look::scaled(ui, 12.0))
                            .color(Look::of(ui).muted),
                    )
                    .frame(false)
                    .truncate(),
                )
                .on_hover_text(&name);
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.as_str()));
            response
        })
        .inner
    };
    let Some(by_tokens) = order else {
        return back(ui);
    };

    let label = phrase(ui, if *by_tokens { "Most tokens" } else { "Newest" });
    let color = Palette::workspace(ui).secondary;
    let sort_width = rows::text_width(ui, label) + 28.0 + ui.spacing().item_spacing.x;
    let sort = |ui: &mut Ui, by_tokens: &mut bool| {
        if rows::text_button(ui, icons::SORT_LINE, Side::Left, label, color)
            .on_hover_text(phrase(ui, "Change prompt order"))
            .clicked()
        {
            *by_tokens = !*by_tokens;
        }
    };
    if ui.available_width() < sort_width + 56.0 {
        let back = back(ui);
        sort(ui, by_tokens);
        return back;
    }
    let title_width = ui.available_width() - sort_width;
    ui.horizontal(|ui| {
        let back = ui
            .allocate_ui_with_layout(
                egui::vec2(title_width, ui.spacing().interact_size.y),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(title_width);
                    back(ui)
                },
            )
            .inner;
        sort(ui, by_tokens);
        back
    })
    .inner
}

fn session_detail_id<'a>(
    tool: Tool,
    id: &'a str,
    canonical: Option<&'a str>,
) -> Option<Cow<'a, str>> {
    if tool == Tool::Codex
        && let Some(canonical) = canonical.filter(|id| is_conversation_uuid(id))
    {
        return Some(Cow::Borrowed(canonical));
    }
    let id = id.trim();
    let id = if id
        .get(..9)
        .is_some_and(|head| head.eq_ignore_ascii_case("reasonix:"))
    {
        &id[9..]
    } else {
        id
    };
    if id.is_empty()
        || id.contains(['/', '\\'])
        || id.chars().any(char::is_control)
        || id
            .get(..15)
            .is_some_and(|head| head.eq_ignore_ascii_case("reasonix-stats:"))
    {
        return None;
    }
    if is_conversation_uuid(id) {
        return Some(Cow::Borrowed(id));
    }
    let ids: Vec<_> = (0..id.len().saturating_sub(35))
        .filter_map(|offset| {
            id.get(offset..offset + 36)
                .filter(|part| is_conversation_uuid(part))
        })
        .collect();
    if ids.len() > 1 {
        return (tool != Tool::Codex).then(|| Cow::Owned(ids.join(" · ")));
    }
    if let Some(rollout) = id.strip_prefix("rollout-")
        && let Some(prefix) = rollout.as_bytes().get(..20)
        && dated_session_prefix(prefix)
        && matches!(prefix[16], b':' | b'-')
        && prefix[17..19].iter().all(u8::is_ascii_digit)
        && prefix[19] == b'-'
        && let Some(suffix) = rollout.get(20..).filter(|suffix| !suffix.is_empty())
    {
        return Some(Cow::Borrowed(ids.first().copied().unwrap_or(suffix)));
    }
    (!dated_session_prefix(id.as_bytes())).then_some(Cow::Borrowed(id))
}

fn dated_session_prefix(value: &[u8]) -> bool {
    value.get(..16).is_some_and(|prefix| {
        prefix.iter().enumerate().all(|(index, ch)| match index {
            4 | 7 => *ch == b'-',
            10 => *ch == b'T',
            13 => matches!(ch, b':' | b'-'),
            _ => ch.is_ascii_digit(),
        })
    })
}

fn session_id_line(ui: &mut Ui, id: &str, palette: Palette) -> egui::Response {
    let copy_state = ui.make_persistent_id("session-id-copy-feedback");
    let current_id = ui.make_persistent_id(("session-copy-id", id));
    let now = ui.input(|input| input.time);
    let copied = ui
        .data(|data| data.get_temp::<(egui::Id, f64)>(copy_state))
        .is_some_and(|(id, until)| id == current_id && now < until);
    let copy_width = 14.0 + ui.spacing().item_spacing.x;
    let row_id = ui.make_persistent_id(("session-detail-id-line", id));
    ui.scope_builder(egui::UiBuilder::new().scope_id(row_id), |ui| {
        ui.horizontal(|ui| {
            let label_width = (ui.available_width() - copy_width).max(0.0);
            ui.allocate_ui_with_layout(
                egui::vec2(label_width, ui.text_style_height(&egui::TextStyle::Small)),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(id)
                                .monospace()
                                .small()
                                .color(palette.secondary),
                        )
                        .truncate(),
                    )
                    .on_hover_text(id);
                },
            );
            let (icon, label) = if copied {
                (icons::CHECK, phrase(ui, "Copied"))
            } else {
                (icons::COPY, phrase(ui, "Copy session ID"))
            };
            // The mark is as high as the text. It can be pressed a little around it.
            let height = ui.text_style_height(&egui::TextStyle::Small);
            let (_, place) = ui.allocate_space(egui::vec2(14.0, height));
            let button = ui.make_persistent_id("copy");
            let copy = ui.interact(place.expand(3.0), button, egui::Sense::click());
            copy.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            let look = Look::of(ui);
            let ink = if copy.hovered() || copy.has_focus() {
                look.text
            } else {
                look.muted.gamma_multiply(0.72)
            };
            let mark = egui::Rect::from_center_size(place.center(), egui::Vec2::splat(9.0));
            icons::paint(ui.painter(), icon, mark, ink);
            if copy.has_focus() {
                let ring = egui::Stroke::new(1.0, look.accent);
                ui.painter()
                    .rect_stroke(place.expand(2.0), 3, ring, egui::StrokeKind::Inside);
            }
            let copy = copy.on_hover_text(label);
            if copy.clicked() {
                ui.ctx().copy_text(id.to_owned());
                ui.data_mut(|data| data.insert_temp(copy_state, (current_id, now + 0.9)));
                ui.ctx().request_repaint();
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(900));
            }
            copy
        })
        .inner
    })
    .inner
}

fn cost_text(
    language: Language,
    currency: currency::Display,
    usd: f64,
    tokens: u128,
    unpriced: u128,
) -> Option<String> {
    (usd.is_finite() && usd > 0.0).then(|| currency.reported_cost(language, usd, tokens, unpriced))
}

fn session_totals_summary(
    ui: &mut Ui,
    session: &Session,
    aliases: &Aliases,
    palette: Palette,
    scoped: Option<(u128, bool)>,
) {
    let label = RichText::new(phrase(ui, "Session totals"))
        .small()
        .color(palette.secondary);
    egui::CollapsingHeader::new(label)
        .id_salt(("session-totals", session.tool.name(), &session.id))
        .show(ui, |ui| {
            if let Some((tokens, partial)) = scoped {
                let caption = if partial {
                    "recorded tokens in this range · Partial usage"
                } else {
                    "recorded tokens in this range"
                };
                detail_tokens::range_total(ui, tokens, phrase(ui, caption), true);
                ui.separator();
            }
            ui.small(phrase(ui, "All dates"));
            session_usage(ui, session, aliases);
        });
}

fn session_usage(ui: &mut Ui, session: &Session, aliases: &Aliases) {
    for (model, tokens) in &session.models {
        detail_tokens::metric(ui, model_label(aliases, model), tokens.total());
    }
    ui.separator();
    let tokens = session.tokens;
    for (label, count) in [
        ("Input", tokens.input),
        ("Output", tokens.output),
        ("Cache read", tokens.cache_read),
        ("Cache write", tokens.cache_write),
        ("Reasoning", tokens.reasoning),
    ] {
        if count != 0 || label != "Reasoning" {
            detail_tokens::metric(ui, phrase(ui, label), count);
        }
    }
}

fn session_cost(
    language: Language,
    currency: currency::Display,
    session: &Session,
) -> Option<String> {
    cost_text(
        language,
        currency,
        session.local_cost.usd,
        session.total().into(),
        session.local_cost.unpriced.into(),
    )
}

/// The part of a usage bar that is not filled.
fn track(ui: &Ui) -> egui::Color32 {
    let look = Look::of(ui);
    look.tint(look.sunken, 0.46)
}

fn paint_bar(ui: &Ui, area: egui::Rect, ratio: f32, color: egui::Color32) {
    let height = 5.0;
    let bar = egui::Rect::from_min_size(area.left_top(), egui::vec2(area.width(), height));
    ui.painter().rect_filled(bar, 2, track(ui));
    if ratio > 0.0 {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(bar.left_top(), egui::vec2(bar.width() * ratio, height)),
            2,
            color,
        );
    }
}

pub(super) fn cache_hit_label(tokens: Tokens) -> Option<String> {
    let input = u128::from(tokens.input);
    let read = u128::from(tokens.cache_read);
    let write = u128::from(tokens.cache_write);
    if read == 0 && write == 0 {
        return None;
    }
    if read > 0 && read * 100 < input + read + write {
        return Some("<1%".into());
    }
    super::dashboard_ribbon::cache_share([input, read, write, 0]).map(|share| format!("{share}%"))
}

fn session_cache_label(session: &Session) -> Option<String> {
    if !session.usage_available() || session.native_total.is_some() {
        return None;
    }
    cache_hit_label(session.tokens)
}

fn call_label(language: Language, session: &Session) -> Option<String> {
    let count = session.recorded_calls.filter(|count| *count > 0)?;
    Some(match count {
        1 => language.phrase("1 call").to_owned(),
        count => language.fill("{count} calls", &[("count", &language.count(count))]),
    })
}

struct SessionRowLayout {
    title: egui::FontId,
    detail: egui::FontId,
    title_height: f32,
    detail_height: f32,
}

impl SessionRowLayout {
    /// The space after the numbers and the bar.
    const END: f32 = 2.0;
    const BAR_GAP: f32 = 4.0;
    const BAR_HEIGHT: f32 = 5.0;
    const FOOTER: f32 = 12.0;

    fn new(ui: &Ui) -> Self {
        let size = egui::TextStyle::Small.resolve(ui.style()).size;
        let title = egui::FontId::monospace(size * 1.2);
        let detail = egui::FontId::monospace(size);
        Self {
            title,
            detail,
            title_height: (size * 1.5).round(),
            detail_height: (size * 1.3).round(),
        }
    }

    /// The space behind a row that the pointer or the keyboard is on.
    fn around(area: egui::Rect) -> egui::Rect {
        area.with_min_y(area.top() - 4.0).shrink(1.0)
    }

    fn height(&self) -> f32 {
        self.title_height
            + 2.0 * self.detail_height
            + Self::BAR_GAP
            + Self::BAR_HEIGHT
            + Self::FOOTER
    }
}

fn compact_activity(session: &Session, today: NaiveDate) -> Option<String> {
    let timestamp = local_time(session)?;
    Some(short_time(timestamp, today))
}

fn short_time(time: DateTime<Local>, today: NaiveDate) -> String {
    let format = if time.date_naive() == today {
        "%H:%M"
    } else {
        "%m/%d %H:%M"
    };
    time.format(format).to_string()
}

pub(super) fn activity_name(state: State) -> &'static str {
    match state {
        State::Idle => "Idle",
        State::Running => "Running",
        State::Waiting => "Waiting for you",
    }
}

fn state_index(state: State) -> usize {
    match state {
        State::Idle => 0,
        State::Running => 1,
        State::Waiting => 2,
    }
}

fn claude_process_row(
    ui: &mut Ui,
    layout: &SessionRowLayout,
    id: &str,
    title: &str,
    state: State,
) -> egui::Response {
    let palette = Palette::workspace(ui);
    let width = (ui
        .available_rect_before_wrap()
        .right()
        .min(ui.clip_rect().right())
        - ui.available_rect_before_wrap().left())
    .max(0.0);
    let (_, area) = ui.allocate_space(egui::vec2(width, layout.height()));
    let tool = process_tool(id);
    let id = ui.make_persistent_id(("session-result", tool.index(), id));
    let response = ui.interact(area, id, egui::Sense::click());
    let status = phrase(ui, activity_name(state));
    let tokens = phrase(ui, "Tokens unavailable");
    let name = format!("{title} · {status} · {tokens}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &name));
    if response.hovered() {
        ui.painter()
            .rect_filled(SessionRowLayout::around(area), 8, palette.card);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            SessionRowLayout::around(area),
            8,
            egui::Stroke::new(1.0, palette.warning),
            egui::StrokeKind::Inside,
        );
    }
    let top = area.top();
    let left = area.left() + 17.0;
    let right = area.right() - SessionRowLayout::END;
    let mark = egui::pos2(area.left() + 6.0, top + layout.title_height / 2.0);
    marks::paint(ui, Mark::Tool(tool), mark, 11.0, palette.text);
    let live = RowLive {
        state,
        ..Default::default()
    };
    paint_state(ui, mark, live, palette);
    let title = RichText::new(title)
        .font(layout.title.clone())
        .color(palette.text);
    fading(ui, egui::pos2(left, top), right - left - 34.0, title);
    ui.painter().text(
        egui::pos2(right, top),
        egui::Align2::RIGHT_TOP,
        "—",
        layout.title.clone(),
        palette.text,
    );
    ui.painter().text(
        egui::pos2(left, top + layout.title_height),
        egui::Align2::LEFT_TOP,
        status,
        layout.detail.clone(),
        palette.secondary,
    );
    ui.painter().hline(
        area.left()..=right,
        area.bottom() - 1.0,
        egui::Stroke::new(1.0, Look::of(ui).line(0.06)),
    );
    response.on_hover_text(name)
}

enum Opened {
    Session(usize),
    Group((GroupKind, Tool, String)),
    Process(String),
}

/// The first of `count` rows for which `reached` holds, or `count`. It holds for every later row.
fn first_row(count: usize, reached: impl Fn(usize) -> bool) -> usize {
    let (mut start, mut end) = (0, count);
    while start < end {
        let middle = start + (end - start) / 2;
        if reached(middle) {
            end = middle;
        } else {
            start = middle + 1;
        }
    }
    start
}

/// The ID under a session that has only its project's name, which other sessions can share.
fn row_id(row: &IndexedSession, grouped: bool) -> Option<Cow<'_, str>> {
    let named = grouped
        || row.titled
        || row.title_hidden
        || row.is_retained()
        || row.session.projects.is_empty();
    let id = match &row.owner {
        // The ID of the device comes first.
        Some(_) => row.session.id.rsplit('/').next().unwrap_or_default(),
        None => &row.session.id,
    };
    (!named)
        .then(|| session_detail_id(row.session.tool, id, None))
        .flatten()
}

/// How many lines a row has below the ones of every row.
fn more_lines(row: &IndexedSession, grouped: bool) -> usize {
    usize::from(row_id(row, grouped).is_some()) + usize::from(row.owner.is_some())
}

/// What a row shows while its session is live.
#[derive(Clone, Copy, Default)]
pub(super) struct RowLive<'a> {
    pub(super) state: State,
    pub(super) context: Option<Context>,
    /// The last context size, which the cache note still names.
    size: Option<Context>,
    pub(super) cache_minutes: Option<i64>,
    pub(super) setup: Option<&'a Setup>,
}

impl<'a> RowLive<'a> {
    pub(super) fn of(item: &'a HomeSession, now: DateTime<Utc>) -> Self {
        Self {
            state: item.state(now),
            context: item.context(now),
            size: item.last_context(),
            cache_minutes: item.cache_minutes(now),
            setup: Some(&item.setup),
        }
    }

    /// A session of another device, which shares its state and its context.
    pub(super) fn shared(
        state: State,
        context: Option<Context>,
        cache: Option<PromptCache>,
        now: DateTime<Utc>,
    ) -> Self {
        let minutes = |cache: PromptCache| crate::usage::minutes_left(cache.ends_ms(), now);
        Self {
            state,
            context,
            size: context,
            cache_minutes: cache.and_then(minutes),
            ..Self::default()
        }
    }

    fn name(self) -> Option<&'static str> {
        match self.state {
            State::Idle => None,
            state => Some(activity_name(state)),
        }
    }
}

struct RowView<'a> {
    range: SessionRange,
    today: NaiveDate,
    live: RowLive<'a>,
    group: Option<&'a SessionGroup>,
    /// The group whose page shows the row.
    page: Option<GroupKind>,
}

/// The day, tokens and usage that a list row shows for its session or group.
fn list_usage<'a>(
    index: &'a SessionIndex,
    groups: Option<&'a BTreeMap<usize, SessionGroup>>,
    (range, today): (SessionRange, NaiveDate),
    position: usize,
) -> (Option<NaiveDate>, u64, &'a Session) {
    if let Some(group) = groups.and_then(|groups| groups.get(&position)) {
        return (group.day, group.tokens, &group.usage);
    }
    let row = &index.rows[position];
    let (day, tokens) = row.coverage(range, today).unwrap_or_default();
    (day, tokens, row.usage(range).0)
}

/// The name the scanner uses for a model that a transcript spells in full.
fn scanner_model<'a>(session: &'a Session, latest: &'a str) -> &'a str {
    let plain = |name: &str| {
        let name = name.to_lowercase().replace('.', "-");
        match name.rsplit_once('-') {
            Some((start, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => {
                start.to_owned()
            }
            _ => name,
        }
    };
    let latest_plain = plain(latest);
    let mut models = session.models.keys();
    models
        .find(|name| plain(name) == latest_plain)
        .map_or(latest, String::as_str)
}

fn used_models(session: &Session) -> impl Iterator<Item = (&str, u64)> {
    let models = session.models.iter();
    models
        .map(|(name, tokens)| (name.as_str(), tokens.total()))
        .filter(|(_, tokens)| *tokens > 0)
}

/// The latest model with the number of others, and the reasoning effort.
pub(super) fn model_text(
    language: Language,
    session: &Session,
    setup: &Setup,
    aliases: &Aliases,
) -> String {
    let count = used_models(session).count();
    let mut text = match &setup.model {
        Some(latest) => {
            let latest = scanner_model(session, latest);
            let others = used_models(session).filter(|(name, _)| *name != latest);
            let label = model_label(aliases, latest);
            match others.count() {
                0 => label.to_owned(),
                others => format!("{label} +{others}"),
            }
        }
        None if count > 1 => language.fill("{count} models", &[("count", &count)]),
        None => used_models(session)
            .next()
            .map_or("", |(name, _)| model_label(aliases, name))
            .to_owned(),
    };
    if let Some(effort) = &setup.effort {
        text.push_str(if text.is_empty() { "" } else { " · " });
        text.push_str(effort);
    }
    text
}

/// Each model with its tokens and share, when the label can't say it all.
fn model_tooltip(ui: &mut Ui, session: &Session, setup: &Setup, aliases: &Aliases) {
    let latest = setup
        .model
        .as_deref()
        .map(|name| scanner_model(session, name));
    if let Some(latest) = latest {
        let label = phrase(ui, "Last used");
        ui.small(format!("{label}: {}", model_label(aliases, latest)));
    }
    let mut models: Vec<_> = used_models(session).collect();
    models.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let named: u64 = models.iter().map(|(_, tokens)| tokens).sum();
    let total = session.total().max(named);
    let mode = detail_tokens::Mode::read(ui);
    let language = desktop_locale::language(ui);
    egui::Grid::new("session-models").show(ui, |ui| {
        let rest = (total > named).then_some(("Unclassified", total - named));
        for (name, tokens) in models.into_iter().chain(rest) {
            ui.small(phrase(ui, model_label(aliases, name)));
            ui.small(mode.count(tokens, language));
            ui.small(share_text(tokens as f64 / total as f64, 0.01));
            ui.end_row();
        }
    });
}

fn has_model_tooltip(session: &Session, setup: &Setup) -> bool {
    let latest = setup
        .model
        .as_deref()
        .map(|name| scanner_model(session, name));
    used_models(session).count() > 1
        || latest.is_some_and(|latest| used_models(session).any(|(name, _)| name != latest))
}

fn share_text(share: f64, least: f64) -> String {
    if share > 0.0 && share < least {
        "<1%".to_owned()
    } else {
        format!("{:.0}%", (share * 100.0).min(100.0).round())
    }
}

fn speed_label(language: Language, session: &Session) -> Option<String> {
    let timed = session.metadata.timed;
    let rate = (timed.timed_output_tokens * 1000)
        .checked_add(timed.total_duration_ms / 2)?
        .checked_div(timed.total_duration_ms)?;
    (rate > 0).then(|| format!("{} tok/s", language.count(rate)))
}

fn tool_and_model(tool: &str, model: &str) -> String {
    match model {
        "" => tool.to_owned(),
        model if model == tool => tool.to_owned(),
        model => format!("{tool} · {model}"),
    }
}

/// A session with a source title, or a retained one, which the index names in English.
fn shown_title(language: Language, row: &IndexedSession) -> Cow<'_, str> {
    let tool = row.session.tool.name();
    if row.is_retained() && row.title == format!("Retained {tool} session") {
        language
            .fill("Retained {tool} session", &[("tool", &tool)])
            .into()
    } else {
        row.title.as_str().into()
    }
}

fn session_title(
    language: Language,
    row: &IndexedSession,
    range: SessionRange,
    aliases: &Aliases,
) -> String {
    if row.titled {
        return shown_title(language, row).into_owned();
    }
    let model = model_text(language, row.usage(range).0, &row.setup, aliases);
    tool_and_model(row.session.provider_name(), &model)
}

fn group_title(ui: &Ui, head: &IndexedSession, group: &SessionGroup, aliases: &Aliases) -> String {
    match group.kind {
        GroupKind::Subagents if head.titled => head.title.clone(),
        GroupKind::Subagents => {
            let model = model_text(
                desktop_locale::language(ui),
                &group.usage,
                &head.setup,
                aliases,
            );
            tool_and_model(head.session.provider_name(), &model)
        }
        kind => phrase(ui, kind.name()).to_owned(),
    }
}

fn group_count(ui: &Ui, kind: GroupKind, members: usize) -> String {
    let (text, count) = match kind {
        GroupKind::Subagents => ("{count} subagents", members - 1),
        GroupKind::Reviews => ("{count} background runs", members),
        GroupKind::GrokBot => ("{count} activity records", members),
    };
    fill(ui, text, &[("count", &count)])
}

enum RowLine {
    Text(String),
    Activity,
}

struct RowText {
    title: String,
    lines: [RowLine; 2],
    /// The line that names the model, counting from the title.
    model_line: Option<usize>,
    /// Kept whole at the end of the second line.
    count: Option<String>,
}

fn row_text(
    ui: &Ui,
    row: &IndexedSession,
    view: &RowView<'_>,
    usage: &Session,
    tokens: u64,
    aliases: &Aliases,
) -> RowText {
    use RowLine::{Activity, Text as Line};

    let time = || {
        compact_activity(usage, view.today).unwrap_or_else(|| phrase(ui, &row.activity).to_owned())
    };
    let plain = |title: String, lines| RowText {
        title,
        lines,
        model_line: None,
        count: None,
    };
    if row.is_retained() {
        let lines = [Line("Retained usage".to_owned()), Activity];
        return plain(row.title.clone(), lines);
    }
    if let Some(group) = view
        .group
        .filter(|group| group.kind != GroupKind::Subagents)
    {
        let mut latest = fill(ui, "Latest {time}", &[("time", &time())]);
        if let Some((_, newest)) = row.coverage(view.range, view.today)
            && group.kind == GroupKind::Reviews
        {
            let mode = detail_tokens::Mode::read(ui);
            let newest =
                mode.compact_count(newest.min(tokens).into(), desktop_locale::language(ui));
            let _ = write!(latest, " · {newest}");
        }
        let count = group_count(ui, group.kind, group.members.len());
        let title = phrase(ui, group.kind.name()).to_owned();
        return plain(title, [Line(latest), Line(count)]);
    }
    let setup = view.live.setup.unwrap_or(&row.setup);
    let model = model_text(desktop_locale::language(ui), usage, setup, aliases);
    let id = || {
        let id = session_detail_id(row.session.tool, &row.session.id, None);
        Line(id.unwrap_or_default().into_owned())
    };
    if view.page == Some(GroupKind::Reviews) {
        let title = [model, time()];
        let title = title.iter().filter(|part| !part.is_empty());
        return RowText {
            model_line: Some(0),
            ..plain(
                title.map(String::as_str).collect::<Vec<_>>().join(" · "),
                [Activity, id()],
            )
        };
    }
    let count = view
        .group
        .map(|group| group_count(ui, group.kind, group.members.len()));
    let provider = row.session.provider_name();
    let full = tool_and_model(provider, &model);
    let project = row
        .session
        .projects
        .first()
        .filter(|_| view.group.is_none() && view.page.is_none() && !row.title_hidden);
    let title = if row.titled {
        Some(shown_title(desktop_locale::language(ui), row))
    } else {
        project.map(|name| Cow::Borrowed(name.as_str()))
    };
    let Some(title) = title else {
        return RowText {
            model_line: Some(0),
            count,
            ..plain(full, [Activity, id()])
        };
    };
    // The tool's own mark already says Claude Code or Codex.
    let named =
        matches!(row.session.tool, Tool::Claude | Tool::Codex) && Options::of(ui.ctx()).tool_icons;
    let line = if named && !model.is_empty() {
        model
    } else {
        full
    };
    RowText {
        model_line: Some(1),
        count,
        ..plain(title.into_owned(), [Line(line), Activity])
    }
}

fn you_color(palette: Palette) -> egui::Color32 {
    if palette.dark {
        egui::Color32::from_rgb(0xbd, 0xa5, 0xf5)
    } else {
        egui::Color32::from_rgb(0x6b, 0x47, 0xb8)
    }
}

/// The caution and low colours of the context meter.
pub(super) fn context_color(left: u8, palette: Palette) -> Option<egui::Color32> {
    match left {
        0..=10 => Some(palette.warning),
        11..=30 => Some(palette.caution()),
        _ => None,
    }
}

/// Marks a running or waiting session on the corner of its tool's mark.
fn paint_state(ui: &Ui, tool_mark: egui::Pos2, live: RowLive<'_>, palette: Palette) {
    let center = tool_mark + egui::vec2(4.0, 4.0);
    let paint = ui.painter();
    if live.name().is_some() {
        paint.circle_filled(center, 4.0, palette.panel);
    }
    match live.state {
        State::Running => {
            paint.circle_filled(center, 2.5, palette.success());
        }
        State::Waiting => {
            paint.circle_filled(center, 3.5, palette.warning);
            let stroke = egui::Stroke::new(1.2, palette.panel);
            paint.vline(center.x, center.y - 2.2..=center.y + 0.5, stroke);
            paint.circle_filled(center + egui::vec2(0.0, 1.9), 0.7, palette.panel);
        }
        State::Idle => {}
    }
}

/// The green dot at the corner of an icon whose device or tool works.
pub(super) fn live_dot(ui: &Ui, icon: egui::Pos2, palette: Palette) {
    let running = RowLive {
        state: State::Running,
        ..Default::default()
    };
    paint_state(ui, icon, running, palette);
}

/// Draws a line that fades and scrolls when it's wider than `width`. Returns its area.
fn fading(ui: &Ui, at: egui::Pos2, width: f32, text: RichText) -> egui::Rect {
    let galley = egui::WidgetText::from(text.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let width = width.max(1.0).min(galley.size().x);
    let area = egui::Rect::from_min_size(at, egui::vec2(width, galley.size().y));
    if galley.size().x > width {
        overflow_text::inside(ui, area, text);
    } else {
        ui.painter().galley(at, galley, egui::Color32::PLACEHOLDER);
    }
    area
}

/// Draws the context meter, or the prompt cache once the context is quiet, up to `right`.
pub(super) fn paint_status(
    ui: &Ui,
    right_top: egui::Pos2,
    font: &egui::FontId,
    live: RowLive<'_>,
    palette: Palette,
) -> Option<egui::Rect> {
    const METER: egui::Vec2 = egui::vec2(20.0, 3.0);
    let layout = |text, color| ui.painter().layout_no_wrap(text, font.clone(), color);
    if let Some(context) = live.context {
        let left = context.percent_left();
        let tone = context_color(left, palette);
        let shown = session_settings::context_percent(ui, context);
        let text = layout(format!("{shown}%"), tone.unwrap_or(palette.secondary));
        let widest = layout("100%".to_owned(), palette.secondary).size().x;
        let area = egui::Rect::from_min_max(
            right_top - egui::vec2(METER.x + 4.0 + widest, 0.0),
            right_top + egui::vec2(0.0, text.size().y),
        );
        let meter = egui::Rect::from_center_size(
            area.left_center() + egui::vec2(METER.x / 2.0, 0.0),
            METER,
        );
        let mut fill = meter;
        fill.set_width(METER.x * f32::from(shown) / 100.0);
        ui.painter()
            .rect_filled(meter, 1, palette.secondary.gamma_multiply(0.25));
        let bar = match tone {
            // The bar needs no reading, so it keeps the bright yellow in a light window.
            Some(tone) if tone == palette.caution() => egui::Color32::from_rgb(0xf1, 0xd9, 0x73),
            tone => tone.unwrap_or(palette.secondary.gamma_multiply(0.75)),
        };
        ui.painter().rect_filled(fill, 1, bar);
        ui.painter().galley(
            right_top - egui::vec2(text.size().x, 0.0),
            text,
            palette.secondary,
        );
        return Some(area);
    }
    let minutes = live.cache_minutes?;
    let text = fill(ui, "Cache {minutes}m", &[("minutes", &minutes)]);
    let text = layout(text, palette.secondary);
    let min = right_top - egui::vec2(text.size().x, 0.0);
    let area = egui::Rect::from_min_size(min, text.size());
    ui.painter().galley(min, text, palette.secondary);
    Some(area)
}

fn status_tooltip(ui: &mut Ui, live: RowLive<'_>) {
    if let Some(size) = live.context.or(live.size) {
        let [tokens, window] =
            [size.tokens, size.window].map(|size| Compact::default().count(size));
        ui.small(format!("{tokens} / {window}"));
    }
    if let Some(minutes) = live.cache_minutes {
        ui.small(fill(ui, "Cache ~{minutes}m left", &[("minutes", &minutes)]));
    }
}

fn tool_subtotal(
    ui: &mut Ui,
    tool: Tool,
    selected: SessionTotals,
    total: SessionTotals,
    currency: currency::Display,
) {
    let palette = Palette::workspace(ui);
    let known = selected.has_known_usage || !selected.has_missing_usage;
    let tokens = if known {
        desktop_locale::language(ui).count(selected.tokens)
    } else {
        "—".to_owned()
    };
    let share = (known && total.tokens > 0)
        .then(|| share_text(selected.tokens as f64 / total.tokens as f64, 0.005));
    let price = cost_text(
        desktop_locale::language(ui),
        currency,
        selected.cost_usd,
        selected.tokens,
        selected.unpriced,
    );
    let spacing = ui.spacing_mut();
    spacing.item_spacing.y = 2.0;
    spacing.interact_size.y = 0.0;
    let line = |ui: &mut Ui, left: RichText, right: RichText| {
        ui.horizontal(|ui| {
            ui.label(left.color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(right);
            });
        });
    };
    let small = |text: String| RichText::new(text).small();
    line(
        ui,
        RichText::new(fill(ui, "{tool} subtotal", &[("tool", &tool.name())])),
        RichText::new(tokens).monospace().color(palette.text),
    );
    line(
        ui,
        small(share.map_or_else(String::new, |share| {
            fill(ui, "{percent} of total", &[("percent", &share)])
        })),
        small(price.unwrap_or_else(|| "—".to_owned())).color(palette.secondary),
    );
    ui.add_space(10.0);
    let edge = egui::Stroke::new(1.0, Look::of(ui).line(0.06));
    let (area, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(area.x_range(), area.center().y, edge);
}

fn session_row(
    ui: &mut Ui,
    row: &IndexedSession,
    layout: &SessionRowLayout,
    max: u64,
    aliases: &Aliases,
    currency: currency::Display,
    view: RowView<'_>,
) -> egui::Response {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let color = palette.tool_color(row.session.tool);
    let live = view.live;
    let (day, tokens, session) = match view.group {
        Some(group) => (group.day, group.tokens, &group.usage),
        None => {
            let (day, tokens) = row.coverage(view.range, view.today).unwrap_or_default();
            (day, tokens, row.usage(view.range).0)
        }
    };
    let retained = row.is_retained();
    let mode = detail_tokens::Mode::read(ui);
    let bounds = ui.available_rect_before_wrap();
    let width = (bounds.right().min(ui.clip_rect().right()) - bounds.left()).max(0.0);
    let own_id = row_id(row, view.group.is_some() || view.page.is_some());
    let more = more_lines(row, view.group.is_some() || view.page.is_some()) as f32;
    let more = more * layout.detail_height;
    let (_, area) = ui.allocate_space(egui::vec2(width, layout.height() + more));
    let left = area.left() + 17.0;
    let right = area.right() - SessionRowLayout::END;
    let top = area.top();
    let line_tops = [
        top + layout.title_height,
        top + layout.title_height + layout.detail_height,
    ];
    let id = ui.make_persistent_id(("session-result", row.session.tool.index(), &row.session.id));
    let response = ui.interact(area, id, egui::Sense::click());

    let retained_date = day.filter(|_| retained).map(|day| day.to_string());
    let time = (!retained)
        .then(|| compact_activity(session, view.today))
        .flatten()
        .or(retained_date)
        .unwrap_or_else(|| phrase(ui, &row.activity).to_owned());
    let subagent = row.session.metadata.parent.is_some() && view.page.is_none();
    let archived = row.session.metadata.kept && view.group.is_none();
    let marks = [(subagent, "Subagent"), (archived, "Archived")];
    let marks = marks.into_iter().filter(|(shown, _)| *shown);
    let activity = (marks.map(|(_, mark)| phrase(ui, mark)))
        .chain([time.as_str()])
        .collect::<Vec<_>>()
        .join(" · ");
    let calls = call_label(language, session);
    let cache = if retained {
        None
    } else {
        session_cache_label(session)
    };
    let speed = speed_label(language, session);
    let price = session_cost(language, currency, session);
    let has_usage = session.usage_available();
    let amount = if has_usage {
        mode.count(tokens, language)
    } else {
        "—".to_owned()
    };
    let shown = row_text(ui, row, &view, session, tokens, aliases);

    let mut name = format!("{} · {}", shown.title, row.session.provider_name());
    let mut say = |part: &str| {
        name.push_str(" · ");
        name.push_str(part);
    };
    if let Some(state) = live.name() {
        say(phrase(ui, state));
    }
    if has_usage {
        say(&desktop_locale::tokens_label(ui, tokens));
    } else {
        say(phrase(ui, "Tokens unavailable"));
    }
    say(&activity);
    if let Some(owner) = &row.owner {
        say(&owner.name);
    }
    if retained {
        say(phrase(ui, "Retained usage"));
    }
    let members = view
        .group
        .map(|group| group_count(ui, group.kind, group.members.len()));
    for part in [&calls, &speed, &price, &members].into_iter().flatten() {
        say(part);
    }
    if let Some(cache) = &cache {
        say(&fill(ui, "{percent} cache hit", &[("percent", cache)]));
    }
    if let Some(context) = live.context {
        say(&session_settings::context_text(ui, context));
    } else if let Some(minutes) = live.cache_minutes {
        say(&fill(ui, "Cache {minutes}m", &[("minutes", &minutes)]));
    }
    if !row.titled && view.group.is_none() {
        say(&row.session.id);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &name));

    let text = |label: &str, font: &egui::FontId, width: f32, color| {
        egui::WidgetText::from(RichText::new(label).font(font.clone()).color(color)).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            width.max(1.0),
            egui::TextStyle::Body,
        )
    };
    let metrics_limit = area.width() * 0.55;
    let amount = text(&amount, &layout.title, metrics_limit, palette.text);
    let price = price.map(|price| text(&price, &layout.detail, metrics_limit, palette.secondary));
    let metrics_width = amount
        .size()
        .x
        .max(price.as_ref().map_or(0.0, |label| label.size().x))
        .max(66.0_f32.min(metrics_limit));
    let amount_pos = egui::pos2(right - amount.size().x, top);
    if mode.enabled() && has_usage {
        let count = egui::Rect::from_min_max(
            egui::pos2((amount_pos.x - 3.0).max(area.left()), area.top()),
            egui::pos2(area.right(), line_tops[0]),
        );
        let value = ui.interact(count, id.with("tokens"), egui::Sense::click());
        mode.decorate(ui, value, |language| language.count(tokens))
            .on_hover_text(mode.hint(ui));
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(SessionRowLayout::around(area), 8, palette.card);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            SessionRowLayout::around(area),
            8,
            egui::Stroke::new(1.0, color),
            egui::StrokeKind::Inside,
        );
    }
    let mark = egui::pos2(area.left() + 6.0, top + layout.title_height / 2.0);
    let tool = row.session.tool;
    let colors = [palette.text, palette.tool_color(tool)];
    list_mark(ui, Mark::Tool(tool), mark, 11.0, colors);
    paint_state(ui, mark, live, palette);
    ui.painter().galley(amount_pos, amount, palette.text);
    if let Some(price) = price {
        ui.painter().galley(
            egui::pos2(right - price.size().x, line_tops[0]),
            price,
            palette.secondary,
        );
    }
    let status = paint_status(
        ui,
        egui::pos2(right, line_tops[1]),
        &layout.detail,
        live,
        palette,
    );

    let text_width = right - left - metrics_width - 8.0;
    let line = |label: &str, font: &egui::FontId, color, at, width| {
        fading(
            ui,
            at,
            width,
            RichText::new(label).font(font.clone()).color(color),
        )
    };
    let title = egui::pos2(left, top);
    let title = line(&shown.title, &layout.title, palette.text, title, text_width);
    let mut line_rects = [title; 2];
    let metrics = [calls, cache, speed].into_iter().flatten();
    let activity = std::iter::once(activity).chain(metrics);
    let activity = activity.collect::<Vec<_>>().join(" · ");
    for (index, y) in line_tops.into_iter().enumerate() {
        let mut width = match (index, status) {
            (0, _) => text_width,
            (_, Some(status)) => status.left() - left - 6.0,
            (_, None) => right - left,
        };
        let count = shown.count.as_ref().filter(|_| index == 0).map(|count| {
            let count = format!(" · {count}");
            let count = text(&count, &layout.detail, width, palette.secondary);
            width -= count.size().x;
            count
        });
        let label = match &shown.lines[index] {
            RowLine::Text(label) => label,
            RowLine::Activity => &activity,
        };
        let at = egui::pos2(left, y);
        let area = line(label, &layout.detail, palette.secondary, at, width);
        if index == 0 {
            line_rects[1] = area;
        }
        if let Some(count) = count {
            ui.painter()
                .galley(area.right_top(), count, palette.secondary);
        }
    }
    let mut lines_end = line_tops[1] + layout.detail_height;
    if let Some(owner) = &row.owner {
        let kind = device_icons::peer(ui.ctx(), &owner.id, owner.kind);
        let size = layout.detail.size;
        let middle = lines_end + layout.detail_height / 2.0;
        DeviceMark::Peer(kind).paint(ui, egui::pos2(left + size / 2.0, middle), size, false);
        let start = left + size + 4.0;
        let label = text(
            &owner.name,
            &layout.detail,
            right - start,
            palette.secondary,
        );
        let at = egui::pos2(start, lines_end);
        ui.painter().galley(at, label, palette.secondary);
        lines_end += layout.detail_height;
    }
    if let Some(own_id) = own_id {
        let label = text(&own_id, &layout.detail, right - left, palette.secondary);
        ui.painter()
            .galley(egui::pos2(left, lines_end), label, palette.secondary);
    }
    let bar = egui::Rect::from_min_size(
        egui::pos2(
            area.left(),
            line_tops[1] + layout.detail_height + more + SessionRowLayout::BAR_GAP,
        ),
        egui::vec2((right - area.left()).max(0.0), SessionRowLayout::BAR_HEIGHT),
    );
    ui.painter().rect_filled(bar, 2, track(ui));
    if has_usage && tokens > 0 {
        let fraction = (tokens as f32 / max.max(1) as f32).clamp(0.02, 1.0);
        let fraction = motion::bar(ui, id, fraction, motion::watched(ui));
        let fill =
            egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * fraction, bar.height()));
        ui.painter().rect_filled(fill, 2, color);
    }
    ui.painter().hline(
        bar.x_range(),
        area.bottom() - 1.0,
        egui::Stroke::new(1.0, Look::of(ui).line(0.06)),
    );

    let setup = live.setup.unwrap_or(&row.setup);
    if let Some(line) = shown.model_line
        && has_model_tooltip(session, setup)
        && ui.rect_contains_pointer(line_rects[line])
    {
        ui.interact(line_rects[line], id.with("models"), egui::Sense::hover())
            .on_hover_ui(|ui| model_tooltip(ui, session, setup, aliases));
        return response;
    }
    if let Some(status) = status
        && ui.rect_contains_pointer(status)
    {
        ui.interact(status, id.with("status"), egui::Sense::hover())
            .on_hover_ui(|ui| status_tooltip(ui, live));
        return response;
    }
    response
}

fn detail_row_height(ui: &Ui) -> f32 {
    let small = ui.text_style_height(&egui::TextStyle::Small);
    let control = ui.spacing().interact_size.y;
    let prompt = (ui.text_style_height(&egui::TextStyle::Body) + 4.0).max(control);
    let reply = reply_title_height(ui) + small + tool_line_height(ui);
    reply.max(prompt + small.max(control)) + 8.0
}

fn tool_line_font(ui: &Ui) -> egui::FontId {
    egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size)
}

fn tool_line_height(ui: &Ui) -> f32 {
    let font = tool_line_font(ui);
    let mark = ui
        .painter()
        .layout_no_wrap("⊢".to_owned(), font, egui::Color32::WHITE);
    mark.size()
        .y
        .max(ui.text_style_height(&egui::TextStyle::Small))
}

fn reply_title_height(ui: &Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Body)
        .max(ui.text_style_height(&egui::TextStyle::Monospace))
}

fn show_turns(
    ui: &mut Ui,
    turns: &Turns,
    session: &Session,
    aliases: &Aliases,
    currency: currency::Display,
    groups: &mut PromptRows,
) {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let mismatch = session.usage_available()
        && !turns.rows.iter().any(|turn| turn.unavailable)
        && turns.total != u128::from(session.total());
    if !turns.complete {
        ui.label(phrase(ui, "Some turn records could not be read."));
    } else if mismatch && groups.other.is_none() {
        ui.label(phrase(
            ui,
            "Recorded turns do not add up to the session total.",
        ));
    }
    let partial = matches!(groups.pricing, ReplyPricing::Share { partial: true, .. });
    if let Some((tokens, price)) = groups.other {
        let mode = detail_tokens::Mode::read(ui);
        let count = mode.count(tokens, language);
        let mut line = fill(
            ui,
            "Subagents and other usage · {count} tokens",
            &[("count", &count)],
        );
        if let Some(price) = detail_price_text(language, currency, price, partial) {
            let _ = write!(line, " · {price}");
        }
        ui.label(RichText::new(line).small().color(palette.secondary))
            .on_hover_text(phrase(
                ui,
                "The part of the session's total that these replies did not record.",
            ));
    }
    let height = detail_row_height(ui);
    let peak = groups
        .groups
        .iter()
        .map(|group| group.tokens)
        .max()
        .unwrap_or(1)
        .max(1);
    let mut toggle = None;
    let pitch = height + ui.spacing().item_spacing.y;
    let mut area = super::page_scroll();
    if let Some(offset) = groups.restored_scroll(turns, pitch) {
        area = area.vertical_scroll_offset(offset);
    }
    let scroll = area
        .id_salt(("session-turns", session.tool.name(), &session.id))
        .auto_shrink([false, false])
        .show_rows(ui, height, groups.rows.len(), |ui, visible| {
            for position in visible {
                let width = ui.available_width();
                let row = ui.allocate_ui(egui::vec2(width, height), |ui| {
                    ui.set_min_height(height);
                    let spacing = ui.spacing_mut();
                    spacing.item_spacing.y = spacing.item_spacing.y.min(2.0);
                    // The two lines of a prompt are only as high as their text.
                    spacing.interact_size.y = 0.0;
                    let group_index = match groups.rows[position] {
                        DetailRow::Reply { index, number, .. } => {
                            let turn = &turns.rows[index];
                            let price = groups.pricing.price(turn);
                            let origin = match groups.pricing {
                                _ if price.1 > 0 => "No price was available for this reply.",
                                ReplyPricing::Share { partial: true, .. } => {
                                    "This reply's share of the session's known cost. Some of the session's tokens have no price."
                                }
                                ReplyPricing::Share { .. } => {
                                    "This reply's share of the session's estimated cost"
                                }
                                _ => "Reported reply cost",
                            };
                            let price = detail_price_text(language, currency, price, partial)
                                .map(|text| (text, phrase(ui, origin)));
                            ui.scope_builder(
                                egui::UiBuilder::new().scope_id(egui::Id::unique((
                                    "session-reply-counts",
                                    session.tool.name(),
                                    &session.id,
                                    index,
                                ))),
                                |ui| reply_ui(ui, turn, number, price, palette, aliases),
                            );
                            return;
                        }
                        DetailRow::Prompt(index) => index,
                    };
                    let group = &groups.groups[group_index];
                    let expanded = groups.is_expanded(group.source);
                    let prompt = &turns.groups[group.source];
                    ui.horizontal(|ui| {
                        let title = prompt.title.as_deref();
                        let title = title.unwrap_or(phrase(ui, "(session start)"));
                        let mode = detail_tokens::Mode::read(ui);
                        let display = || mode.count(group.tokens, language);
                        let amount = match (group.measured, group.unavailable) {
                            (false, _) => phrase(ui, "Tokens unavailable").to_owned(),
                            (true, true) => fill(ui, "{amount} partial", &[("amount", &display())]),
                            (true, false) => display(),
                        };
                        let amount_width = ui
                            .painter()
                            .layout_no_wrap(
                                amount.clone(),
                                egui::FontId::proportional(crate::desktop_look::scaled(ui, 12.0)),
                                palette.text,
                            )
                            .size()
                            .x;
                        let width = (ui.available_width() - amount_width - 16.0).max(36.0);
                        let id = egui::Id::unique((
                            "session-prompt",
                            session.tool.name(),
                            &session.id,
                            group.source,
                        ));
                        let button = ui
                            .scope_builder(
                                egui::UiBuilder::new().scope_id(id.with("disclosure")),
                                |ui| {
                                    ui.allocate_exact_size(
                                        egui::vec2(
                                            width,
                                            ui.text_style_height(&egui::TextStyle::Body) + 2.0,
                                        ),
                                        egui::Sense::click(),
                                    )
                                    .1
                                },
                            )
                            .inner;
                        let rect = button.rect;
                        button.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title)
                        });
                        let clicked = button.clicked();
                        ui.ctx().accesskit_node_builder(button.id, |node| {
                            node.set_expanded(expanded ^ clicked);
                        });
                        if button.hovered() || button.has_focus() {
                            ui.painter().rect_filled(rect, 4, palette.card);
                        }
                        if button.has_focus() {
                            ui.painter().rect_stroke(
                                rect,
                                4,
                                egui::Stroke::new(1.0, palette.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let icon = if expanded {
                            icons::CHEVRON_DOWN
                        } else {
                            icons::CHEVRON_RIGHT
                        };
                        let mark = egui::Rect::from_center_size(
                            rect.left_center() + egui::vec2(6.0, 0.0),
                            egui::Vec2::splat(12.0),
                        );
                        icons::paint(ui.painter(), icon, mark, palette.secondary);
                        let large = crate::desktop_look::scaled(ui, 12.0);
                        let height = ui.fonts_mut(|fonts| {
                            fonts.row_height(&egui::FontId::monospace(large))
                        });
                        let mut at =
                            egui::pos2(rect.left() + 20.0, rect.center().y - height / 2.0);
                        let mut add = |text: &str, color| {
                            let room = rect.right() - 6.0 - at.x;
                            let text = RichText::new(text).monospace().size(large).color(color);
                            at.x = fading(ui, at, room, text).right();
                        };
                        if prompt.title.is_some() {
                            add(phrase(ui, "You"), you_color(palette));
                            add(" › ", palette.secondary);
                        }
                        add(title, palette.text);
                        button.on_hover_text(title);
                        if clicked {
                            toggle = Some(group.source);
                            ui.ctx().request_repaint();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if group.measured {
                                let text = RichText::new(amount).size(large);
                                let text = if group.unavailable {
                                    text
                                } else {
                                    text.strong()
                                };
                                ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                                    mode.label(ui, text, |language| language.count(group.tokens));
                                });
                            } else {
                                ui.label(amount);
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        let counted = |count: usize, one, many| match count {
                            1 => phrase(ui, one).to_owned(),
                            count => fill(ui, many, &[("count", &count)]),
                        };
                        let mut count = counted(group.reply_count, "1 turn", "{count} turns");
                        let entries = group.replies.len() - group.reply_count;
                        for (number, one, many) in [
                            (entries, "1 usage entry", "{count} usage entries"),
                            (group.tool_count, "1 tool", "{count} tools"),
                        ] {
                            if number > 0 {
                                let _ = write!(count, " · {}", counted(number, one, many));
                            }
                        }
                        let count = if let Some(time) = group.first_reply_at {
                            let time = time.with_timezone(&Local);
                            format!("{} · {count}", short_time(time, Local::now().date_naive()))
                        } else {
                            count
                        };
                        let mut price = detail_price_text(language, currency, group.price, partial);
                        if (!turns.complete || group.unavailable || mismatch)
                            && groups.pricing == ReplyPricing::Reported
                            && group.price.1 == 0
                            && let Some(value) = &mut price
                        {
                            *value = fill(ui, "{price} from recorded rows", &[("price", value)]);
                        }
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if let Some(price) = price {
                                        detail_price_label(ui, &price, palette);
                                    }
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add_space(20.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&count)
                                                        .small()
                                                        .color(palette.secondary),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&count);
                                        },
                                    );
                                },
                            );
                        });
                    });
                    let (mut area, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 5.0),
                        egui::Sense::hover(),
                    );
                    area.min.x += 20.0;
                    let ratio = group.tokens as f32 / peak as f32;
                    let ratio = motion::bar(ui, group.source, ratio, motion::watched(ui));
                    paint_bar(ui, area, ratio, palette.chart_bar);
                    let ends = [area.left() - 20.0, area.right()];
                    let ends = ends.map(|x| egui::pos2(x, area.bottom() + 6.5));
                    let edge = egui::Stroke::new(1.0, Look::of(ui).line(0.1));
                    ui.painter()
                        .extend(egui::Shape::dashed_line(&ends, edge, 3.0, 3.0));
                });
                debug_assert!(
                    row.response.rect.height() <= height + 0.5,
                    "Session detail row {position} exceeded fixed height: {} > {height}",
                    row.response.rect.height(),
                );
            }
        });
    groups.remember_scroll(turns, scroll.state.clamped_offset().y, height, pitch);
    if let Some(source) = toggle {
        groups.toggle(source, turns);
    }
}

fn detail_price_text(
    language: Language,
    currency: currency::Display,
    (usd, unpriced): (Option<f64>, u128),
    partial: bool,
) -> Option<String> {
    let usd = usd.filter(|usd| usd.is_finite());
    if unpriced == 0 {
        return usd.map(|usd| {
            let amount = currency.cost(usd, 0, 0);
            if partial {
                language.fill("{amount} partial", &[("amount", &amount)])
            } else {
                amount
            }
        });
    }
    let missing = language.fill(
        "{count} unpriced tokens",
        &[("count", &language.count(unpriced))],
    );
    Some(match usd.filter(|usd| *usd > 0.0) {
        Some(usd) => format!("{} + {missing}", currency.cost(usd, 0, 0)),
        None => format!("— ({missing})"),
    })
}

fn detail_price_label(ui: &mut Ui, price: &str, palette: Palette) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(price).small().color(palette.secondary)).truncate())
        .on_hover_text(price)
}

fn reply_counts(language: Language, turn: &Turn, count: impl Fn(u128) -> String) -> String {
    let cache = u128::from(turn.cache_read) + u128::from(turn.cache_write);
    let mut counts = language.fill(
        "in {input} · out {output} · cache {cache}",
        &[
            ("input", &count(turn.input.into())),
            ("output", &count(turn.output.into())),
            ("cache", &count(cache)),
        ],
    );
    for (text, tokens) in [
        ("debit −{count}", turn.input_debit),
        ("reason {count}", turn.reasoning),
    ] {
        if tokens > 0 {
            let text = language.fill(text, &[("count", &count(tokens.into()))]);
            let _ = write!(counts, " · {text}");
        }
    }
    counts
}

/// The model and full time of a reply. The page names the session's own once.
fn turn_note(turn: &Turn, aliases: &Aliases) -> String {
    let model = turn.model.as_deref();
    let model = model.map(|model| model_label(aliases, model).to_owned());
    let time = turn.time.map(|time| {
        time.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    });
    model
        .into_iter()
        .chain(time)
        .collect::<Vec<_>>()
        .join(" · ")
}

fn reply_ui(
    ui: &mut Ui,
    turn: &Turn,
    number: usize,
    price: Option<(String, &str)>,
    palette: Palette,
    aliases: &Aliases,
) {
    let mode = detail_tokens::Mode::read(ui);
    let language = desktop_locale::language(ui);
    ui.indent("reply", |ui| {
        let right = egui::Layout::right_to_left(egui::Align::Center);
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), reply_title_height(ui)),
            right,
            |ui| {
                if turn.unavailable {
                    ui.label(phrase(ui, "Tokens unavailable"));
                } else {
                    let total = turn.total();
                    mode.label(
                        ui,
                        RichText::new(mode.count(total, language)).strong(),
                        |language| language.count(total),
                    );
                }
                ui.with_layout(left, |ui| {
                    let label = turn
                        .operation
                        .map(|operation| language.phrase(operation.label()).to_owned())
                        .unwrap_or_else(|| {
                            language.fill("AI Reply #{number}", &[("number", &number)])
                        });
                    let note = turn_note(turn, aliases);
                    let label = egui::Label::new(RichText::new(label).monospace()).truncate();
                    let label = ui.add(label);
                    if !note.is_empty() {
                        label.on_hover_text(note);
                    }
                    if let Some(text) = &turn.text {
                        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        let line = RichText::new(line).small().color(palette.secondary);
                        ui.add(egui::Label::new(line).truncate())
                            .on_hover_text(text);
                    }
                });
            },
        );
        let counts_id = ui.scope_id().with("reply-token-categories");
        let counts = (!turn.unavailable)
            .then(|| reply_counts(language, turn, |tokens| mode.count(tokens, language)));
        let show_counts = |ui: &mut Ui, counts: &str| {
            ui.scope_builder(
                egui::UiBuilder::new().scope_id(counts_id).layout(left),
                |ui| {
                    let exact = reply_counts(language, turn, |tokens| language.count(tokens));
                    let cache = language.fill(
                        "Cache read {read} · cache write {write}",
                        &[
                            ("read", &language.count(turn.cache_read)),
                            ("write", &language.count(turn.cache_write)),
                        ],
                    );
                    let reasoning = language.phrase(if turn.reasoning_separate {
                        "Reasoning is counted separately from output."
                    } else {
                        "Reasoning is included in output when recorded."
                    });
                    let note = format!("{exact}\n{cache}\n{reasoning}");
                    let label =
                        egui::Label::new(RichText::new(counts).small().color(palette.secondary))
                            .truncate();
                    let label = if mode.enabled() {
                        label.selectable(false).sense(egui::Sense::click())
                    } else {
                        label
                    };
                    let response = ui.add(label);
                    mode.decorate(ui, response, |_| exact).on_hover_text(note);
                },
            );
        };
        let move_price =
            counts
                .as_deref()
                .zip(price.as_ref())
                .is_some_and(|(counts, (price, _))| {
                    let font = egui::TextStyle::Small.resolve(ui.style());
                    let measure = |text: &str| {
                        ui.painter()
                            .layout_no_wrap(text.to_owned(), font.clone(), palette.secondary)
                            .size()
                            .x
                    };
                    measure(counts) + measure(price) + ui.spacing().item_spacing.x
                        > ui.available_width()
                });
        let small = egui::vec2(
            ui.available_width(),
            ui.text_style_height(&egui::TextStyle::Small),
        );
        let show_price = |ui: &mut Ui| {
            if let Some((price, origin)) = &price {
                detail_price_label(ui, price, palette).on_hover_text(*origin);
            }
        };
        if counts.is_some() || price.is_some() {
            ui.allocate_ui_with_layout(small, right, |ui| {
                if !move_price {
                    show_price(ui);
                }
                if let Some(counts) = counts.as_deref() {
                    show_counts(ui, counts);
                }
            });
        }
        if move_price || !turn.tools.is_empty() {
            let line = egui::vec2(ui.available_width(), tool_line_height(ui));
            ui.allocate_ui_with_layout(line, right, |ui| {
                if move_price {
                    show_price(ui);
                }
                if !turn.tools.is_empty() {
                    let tools = turn.tools.join(", ");
                    let line = RichText::new(format!("⊢ {tools}")).font(tool_line_font(ui));
                    ui.with_layout(left, |ui| {
                        ui.add(egui::Label::new(line.color(palette.secondary)).truncate())
                            .on_hover_text(&tools);
                    });
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_view<'a>(range: SessionRange, today: NaiveDate, state: State) -> RowView<'a> {
        RowView {
            range,
            today,
            live: RowLive {
                state,
                ..Default::default()
            },
            group: None,
            page: None,
        }
    }

    #[test]
    fn session_detail_id_uses_conversation_identity_without_paths() {
        let thread = "12345678-abcd-4abc-8234-000000000001";
        let trailing = "12345678-abcd-4abc-8234-000000000002";
        let multi = format!("rollout-2026-12-15T14-20-10-{thread}-{trailing}");
        assert_eq!(
            session_detail_id(Tool::Codex, &multi, Some(thread)).as_deref(),
            Some(thread)
        );
        assert!(session_detail_id(Tool::Codex, &multi, None).is_none());
        let one = format!("rollout-2026-12-15T14:20:10-{thread}");
        assert_eq!(
            session_detail_id(Tool::Codex, &one, None).as_deref(),
            Some(thread)
        );
        assert_eq!(
            session_detail_id(Tool::Claude, thread, None).as_deref(),
            Some(thread)
        );
        assert_eq!(
            session_detail_id(Tool::Claude, "Reasonix:offline-fixture", None).as_deref(),
            Some("offline-fixture")
        );
        for id in [
            "2026-12-15T14-20",
            "reasonix-stats:generated",
            "C:\\Workbench\\generated.jsonl",
            "/generated/session.jsonl",
        ] {
            assert!(session_detail_id(Tool::Codex, id, None).is_none());
        }
    }

    #[test]
    fn session_detail_header_keeps_copy_and_sort_available_at_compact_sizes() {
        use egui::epaint::Shape;
        use egui::{Context, Key, Modifiers, OutputCommand, Pos2, Rect};

        enum Focus {
            Back,
            Copy,
        }

        let conversation = "12345678-abcd-4abc-8234-000000000001";
        let title = "Long generated session title with details ".repeat(8);
        for preference in [egui::ThemePreference::Light, egui::ThemePreference::Dark] {
            for width in [212.5, 340.0, 900.0] {
                let ctx = Context::default();
                ctx.set_theme(preference);
                let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 380.0));
                let mut by_tokens = false;
                let mut frame = |events, loaded: bool, focus: Option<Focus>| {
                    let mut back_clicked = false;
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(bounds),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            for style in ui.style_mut().text_styles.values_mut() {
                                style.size *= 1.2;
                            }
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(15, 9))
                                .show(ui, |ui| {
                                    let palette = Palette::workspace(ui);
                                    let back = session_detail_heading(
                                        ui,
                                        &title,
                                        "Sessions",
                                        loaded.then_some(&mut by_tokens),
                                    );
                                    back_clicked = back.clicked();
                                    let copy = session_id_line(ui, conversation, palette);
                                    assert!(bounds.contains_rect(copy.rect));
                                    match focus {
                                        Some(Focus::Back) => back.request_focus(),
                                        Some(Focus::Copy) => copy.request_focus(),
                                        None => (),
                                    }
                                });
                        },
                    );
                    output.textures_delta.clear();
                    (output, back_clicked)
                };
                let labels = |output: &egui::FullOutput, requested| {
                    output.shapes.iter().any(|draw| match &draw.shape {
                        Shape::Text(text) => text.galley.text() == requested,
                        _ => false,
                    })
                };
                let enter = |pressed| egui::Event::Key {
                    key: Key::Enter,
                    physical_key: Some(Key::Enter),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };

                let (initial, _) = frame(Vec::new(), false, Some(Focus::Back));
                assert!(!labels(&initial, "Newest"));
                assert!(initial.platform_output.commands.is_empty());
                let (ready, _) = frame(Vec::new(), true, None);
                // The sort arrows and the check mark are lines through three points.
                let corners = |output: &egui::FullOutput| {
                    let corner = |shape: &Shape| matches!(shape, Shape::Path(path) if path.points.len() == 3);
                    output
                        .shapes
                        .iter()
                        .filter(|draw| corner(&draw.shape))
                        .count()
                };
                let sort_right = ready
                    .shapes
                    .iter()
                    .find_map(|draw| {
                        let Shape::Text(text) = &draw.shape else {
                            return None;
                        };
                        (text.galley.text() == "Newest")
                            .then(|| text.galley.rect.right() + text.pos.x)
                    })
                    .expect("prompt sort label");
                assert!(
                    sort_right <= width && sort_right >= width - 25.0,
                    "{sort_right} at width {width}"
                );
                let (back, back_clicked) = frame(vec![enter(true)], true, None);
                assert!(back_clicked);
                assert!(back.platform_output.commands.is_empty());

                frame(vec![enter(false)], true, Some(Focus::Copy));
                let (copied, _) = frame(vec![enter(true)], true, None);
                assert_eq!(
                    copied.platform_output.commands,
                    [OutputCommand::CopyText(conversation.to_owned())]
                );
                let (confirmation, _) = frame(Vec::new(), true, None);
                assert!(corners(&confirmation) > corners(&ready));
                assert!(confirmation.platform_output.commands.is_empty());
            }
        }
    }

    #[test]
    fn session_summary_keeps_range_totals_and_visible_partial_usage() {
        use crate::session_history::SessionIndex;
        use crate::transcripts::{ClaudeActivityCatalog, PromptGroup};
        use chrono::{TimeZone, Utc};
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let root = tempfile::tempdir().unwrap();
        let projects = root.path().canonicalize().unwrap();
        let id = "12345678-abcd-4abc-8234-000000000001".to_owned();
        std::fs::write(projects.join(format!("{id}.jsonl")), "").unwrap();
        let mut catalog = ClaudeActivityCatalog::default();
        let (sources, _) = catalog.scan(
            [projects].into_iter(),
            vec![(Tool::Claude, id.clone())],
            || false,
            std::time::Duration::from_secs(2),
        );
        let session = Session {
            tool: Tool::Claude,
            id,
            last_active_ms: None,
            tokens: Tokens {
                input: 290,
                ..Default::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        let index = SessionIndex::new(vec![session], sources.clone());
        let models = ModelSettings::open(root.path(), root.path());
        let currency = currency::Settings::open(root.path()).display();
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let stamp = |day: NaiveDate| {
            Local
                .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
                .single()
                .unwrap()
                .with_timezone(&Utc)
        };
        let mut yesterday = Turn::default();
        yesterday.input = 290;
        yesterday.time = Some(stamp(today.pred_opt().unwrap()));
        let mut zero = Turn::default();
        zero.time = Some(stamp(today));
        let mut unavailable = Turn::default();
        unavailable.time = zero.time;
        unavailable.unavailable = true;
        let mut view = SessionView {
            turn_source: index.rows[0].transcript.clone(),
            index: Some(index),
            selected: Some(0),
            turns: Some(Ok(Turns {
                canonical_session_id: None,
                rows: vec![yesterday, zero, unavailable],
                groups: vec![PromptGroup {
                    title: Some("Generated prompt".into()),
                    replies: 0..3,
                    reply_count: 3,
                    started_at: None,
                }],
                complete: true,
                total: 290,
            })),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut frame = |range, day, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 550.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| view.detail(ui, 0, &models, currency, (range, day)),
            );
            output.textures_delta.clear();
            output
        };
        let shows = |frame: &egui::FullOutput, label| {
            frame.shapes.iter().any(|draw| {
                matches!(&draw.shape, egui::epaint::Shape::Text(text) if text.galley.text() == label)
            })
        };
        let first = frame(SessionRange::Today, today, vec![]);
        let zero_caption = "0 recorded tokens in this range · Partial usage";
        assert!(!shows(&first, zero_caption));
        assert!(shows(&first, "Partial usage in this date range."));
        let tree = first.platform_output.accesskit_update.unwrap();
        let (id, _) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Session totals"))
            .expect("summary control");
        let focus = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: *id,
            data: None,
        });
        let focused = frame(SessionRange::Today, today, vec![focus]);
        assert_eq!(focused.platform_output.accesskit_update.unwrap().focus, *id);
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame(SessionRange::Today, today, vec![enter]);
        let opened = frame(SessionRange::Today, today, vec![]);
        assert!(shows(&opened, zero_caption));
        assert!(shows(&opened, "All dates"));
        assert!(shows(&opened, "Input"));
        assert!(shows(&opened, "Partial usage in this date range."));
        let previous = frame(SessionRange::Yesterday, today, vec![]);
        assert!(shows(&previous, "290 recorded tokens in this range"));
        assert!(!shows(&previous, "Partial usage in this date range."));
        let empty = frame(SessionRange::Today, today.succ_opt().unwrap(), vec![]);
        assert!(shows(&empty, "No activity in this period."));
        assert!(!shows(&empty, "290 recorded tokens in this range"));
    }

    #[test]
    fn session_detail_scroll_area_keeps_its_reader_position_after_refresh() {
        use crate::transcripts::{PromptGroup, Turn};
        use egui::{Context, Event, IdSalt, Pos2, Rect};

        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let currency = super::currency::Settings::open(root.path()).display();
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let scope = (SessionRange::AllDates, day);
        let session = Session {
            tool: Tool::Codex,
            id: "generated-scroll-session".to_owned(),
            last_active_ms: None,
            tokens: Tokens {
                input: 120,
                ..Default::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        let mut turns = Turns {
            canonical_session_id: None,
            rows: Vec::new(),
            groups: Vec::new(),
            complete: true,
            total: 120,
        };
        let append = |turns: &mut Turns, number: i64| {
            let time = Some(chrono::DateTime::from_timestamp(1_700_000_000 + number, 0).unwrap());
            let mut reply = Turn::default();
            reply.time = time;
            reply.input = 10;
            let row = turns.rows.len();
            turns.rows.push(reply);
            turns.groups.push(PromptGroup {
                title: Some(format!("Generated prompt {number}")),
                replies: row..row + 1,
                reply_count: 1,
                started_at: time,
            });
        };
        for number in 0..12 {
            append(&mut turns, number);
        }
        let mut groups = PromptRows::default();
        let frame = |turns: &Turns, groups: &mut PromptRows, seed: bool| {
            let mut pitch = 0.0;
            let mut id = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(340.0, 310.0))),
                    events: vec![Event::PointerMoved(Pos2::new(310.0, 250.0))],
                    ..Default::default()
                },
                |ui| {
                    let salt = ("session-turns", session.tool.name(), &session.id);
                    let height = detail_row_height(ui);
                    pitch = height + ui.spacing().item_spacing.y;
                    id = Some(ui.make_persistent_id(IdSalt::new(salt)));
                    if seed {
                        egui::ScrollArea::vertical()
                            .id_salt(salt)
                            .auto_shrink([false, false])
                            .vertical_scroll_offset(pitch * 3.0 + 8.0)
                            .show_rows(ui, height, turns.groups.len(), |ui, rows| {
                                for _ in rows {
                                    ui.allocate_space(egui::vec2(ui.available_width(), height));
                                }
                            });
                    } else {
                        groups.prepare(turns, (&session, scope.0), scope, false);
                        show_turns(ui, turns, &session, &Aliases::default(), currency, groups);
                    }
                },
            );
            output.textures_delta.clear();
            let state = egui::scroll_area::State::load(&ctx, id.unwrap()).unwrap();
            (state.clamped_offset().y, pitch)
        };
        frame(&turns, &mut groups, true);
        let (before, pitch) = frame(&turns, &mut groups, false);
        assert!((before - (pitch * 3.0 + 8.0)).abs() < 1.0);
        append(&mut turns, 12);
        groups.keep_expanded_after(Some(&turns));
        let (after, _) = frame(&turns, &mut groups, false);
        assert!((after - (before + pitch)).abs() < 1.0);
        let (steady, _) = frame(&turns, &mut groups, false);
        assert!((steady - after).abs() < 1.0);
    }

    #[test]
    fn a_reply_shows_its_words_on_the_line_of_its_title() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let text = format!("Sorted.\n\n{}", "All shelves are done. ".repeat(20));
        let frame = |text: Option<&String>| {
            let mut turn = Turn::default();
            turn.input = 10;
            turn.text = text.cloned();
            let mut height = 0.0;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(340.0);
                let palette = Palette::workspace(ui);
                reply_ui(ui, &turn, 1, None, palette, &Aliases::default());
                assert!(ui.min_rect().width() <= 341.0);
                height = ui.min_rect().height();
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.unwrap();
            let shown = tree.nodes.iter().any(|(_, node)| {
                let named = [node.label(), node.value()].into_iter().flatten();
                named
                    .into_iter()
                    .any(|text| text.starts_with("Sorted. All"))
            });
            (shown, height)
        };
        let (shown, height) = frame(Some(&text));
        assert!(shown);
        assert_eq!(frame(None), (false, height));
    }

    #[test]
    fn session_cache_share_uses_input_reads_and_writes() {
        for (input, cache_read, cache_write, label) in [
            (130, 92, 8, Some("40%")),
            (1_000, 1, 0, Some("<1%")),
            (9, 0, 1, Some("0%")),
            (200, 0, 0, None),
            (0, 90, 0, Some("100%")),
            (25_500, 34_500, 0, Some("57%")),
        ] {
            let tokens = Tokens {
                input,
                cache_read,
                cache_write,
                output: 60,
                reasoning: 10,
            };
            assert_eq!(cache_hit_label(tokens).as_deref(), label);
        }
    }

    #[test]
    fn native_session_totals_can_lack_the_input_denominator() {
        let mut session = Session {
            tool: Tool::Reasonix,
            id: "fixture".into(),
            last_active_ms: None,
            tokens: Tokens {
                cache_read: 92,
                ..Tokens::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: Some(290),
            recorded_calls: None,
            metadata: Default::default(),
        };
        assert_eq!(session_cache_label(&session), None);
        session.tool = Tool::Codex;
        session.native_total = None;
        assert_eq!(session_cache_label(&session).as_deref(), Some("100%"));
    }

    #[test]
    fn source_and_retained_rows_keep_totals_while_showing_only_recorded_activity_metrics() {
        use crate::history::{RetainedSession, RetainedSessions};
        use crate::session_history::SessionIndex;
        use egui::epaint::Shape;

        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let now = Local::now();
        let today = now.date_naive();
        let session = Session {
            tool: Tool::Claude,
            id: "generated".into(),
            last_active_ms: Some(now.timestamp_millis()),
            tokens: Tokens {
                input: 130,
                output: 60,
                cache_read: 92,
                cache_write: 8,
                reasoning: 0,
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: Some(2),
            metadata: Default::default(),
        };
        let mut index = SessionIndex::new(vec![session], Default::default());
        index.add_retained(
            RetainedSessions {
                rows: vec![RetainedSession {
                    tool: Tool::Claude,
                    id: "generated-retained".into(),
                    samples: vec![(today, 290)],
                }],
                ..Default::default()
            },
            Default::default(),
        );
        for (row, shows_metrics) in index.rows.iter().zip([true, false]) {
            let state = if shows_metrics {
                State::Waiting
            } else {
                State::Idle
            };
            let context = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(340.0, 550.0),
                )),
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| {
                let layout = SessionRowLayout::new(ui);
                session_row(
                    ui,
                    row,
                    &layout,
                    290,
                    &Aliases::default(),
                    currency,
                    row_view(SessionRange::AllDates, today, state),
                );
            });
            let texts: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            assert!(texts.contains(&"290"), "{texts:?}");
            assert_eq!(
                texts.iter().any(|text| text.contains("2 calls · 40%")),
                shows_metrics,
                "{texts:?}"
            );
            let warning = Palette::active(&context).warning;
            let marked = output
                .shapes
                .iter()
                .any(|draw| matches!(&draw.shape, Shape::Circle(circle) if circle.fill == warning));
            assert_eq!(marked, shows_metrics);
            output.textures_delta.clear();

            let mut compact = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(212.5, 390.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= 1.2;
                    }
                    egui::Frame::new().inner_margin(15).show(ui, |ui| {
                        session_row(
                            ui,
                            row,
                            &SessionRowLayout::new(ui),
                            290,
                            &Aliases::default(),
                            currency,
                            row_view(SessionRange::AllDates, today, state),
                        );
                    });
                },
            );
            let visible_metrics = compact.shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::Text(text)
                    if !text.galley.elided && text.galley.text().contains("2 calls · 40%"))
            });
            assert_eq!(visible_metrics, shows_metrics);
            compact.textures_delta.clear();

            detail_tokens::configure(&context, true, crate::desktop_ui::Units::Western);
            let frame = |events| {
                let mut result = None;
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(340.0, 550.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let layout = SessionRowLayout::new(ui);
                        result = Some(session_row(
                            ui,
                            row,
                            &layout,
                            290,
                            &Aliases::default(),
                            currency,
                            row_view(SessionRange::AllDates, today, state),
                        ));
                        detail_tokens::finish_frame(ui.ctx());
                    },
                );
                output.textures_delta.clear();
                result.unwrap()
            };
            let card = frame(vec![]).rect;
            let click = |position| {
                frame(vec![egui::Event::PointerMoved(position)]);
                let button = |pressed| egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(vec![button(true)]);
                frame(vec![button(false)]).clicked()
            };
            assert!(!click(egui::pos2(card.right() - 10.0, card.top() + 7.0)));
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                let mode = detail_tokens::Mode::read(ui);
                assert_eq!(
                    mode.count(1_250_u64, desktop_locale::Language::English),
                    "1,250"
                );
            });
            output.textures_delta.clear();
            assert!(click(egui::pos2(card.right() - 10.0, card.bottom() - 12.0)));
            assert!(click(egui::pos2(card.left() + 28.0, card.top() + 7.0)));
        }
    }

    #[test]
    fn compact_activity_uses_local_day_and_omits_invalid_times() {
        use chrono::TimeZone;

        let day = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let timestamp = Local
            .from_local_datetime(&day.and_hms_opt(13, 45, 0).unwrap())
            .single()
            .unwrap();
        let mut session = Session {
            tool: Tool::Codex,
            id: "generated".into(),
            last_active_ms: Some(timestamp.timestamp_millis()),
            tokens: Tokens::default(),
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        assert_eq!(compact_activity(&session, day).as_deref(), Some("13:45"));
        assert_eq!(
            compact_activity(&session, day.succ_opt().unwrap()).as_deref(),
            Some("12/16 13:45")
        );
        for invalid in [None, Some(0), Some(i64::MAX)] {
            session.last_active_ms = invalid;
            assert_eq!(compact_activity(&session, day), None);
        }
    }

    #[test]
    fn wide_activity_metrics_do_not_overlap_on_a_narrow_row() {
        let ctx = egui::Context::default();
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let now = Local::now();
        let session = Session {
            tool: Tool::Claude,
            id: "generated-metrics".into(),
            last_active_ms: Some(now.timestamp_millis()),
            tokens: Tokens {
                input: 290,
                ..Default::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: Some(u64::MAX),
            metadata: Default::default(),
        };
        let index = crate::session_history::SessionIndex::new(vec![session], Default::default());
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(165.0, 390.0),
                )),
                ..Default::default()
            },
            |ui| {
                for font in ui.style_mut().text_styles.values_mut() {
                    font.size *= 2.0;
                }
                session_row(
                    ui,
                    &index.rows[0],
                    &SessionRowLayout::new(ui),
                    290,
                    &Aliases::default(),
                    currency,
                    row_view(SessionRange::AllDates, now.date_naive(), State::Waiting),
                );
            },
        );
        output.textures_delta.clear();
        let lines: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|paint| match &paint.shape {
                egui::epaint::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        let metric = lines
            .iter()
            .find(|text| text.galley.text().contains("calls"))
            .unwrap();
        let metric_rect = metric.galley.rect.translate(metric.pos.to_vec2());
        for other in lines.iter().filter(|text| {
            !std::ptr::eq(**text, *metric) && (text.pos.y - metric.pos.y).abs() < 0.5
        }) {
            let span = other.galley.rect.translate(other.pos.to_vec2());
            assert!(
                span.right() < metric_rect.left(),
                "activity overlaps {}",
                metric.galley.text()
            );
        }
    }

    #[test]
    fn focused_session_keeps_its_id_when_the_list_reorders() {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId, TreeUpdate};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let dir = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(dir.path()).display();
        let day = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let fixture = |tool, id: &str, output| Session {
            tool,
            id: id.into(),
            last_active_ms: None,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: Some(1),
            metadata: Default::default(),
        };
        let mut sessions = vec![
            fixture(Tool::Codex, "shared-id", 340),
            fixture(Tool::Claude, "shared-id", 290),
            fixture(Tool::Codex, "refresh-id", 400),
            fixture(Tool::Reasonix, "unknown-id", 1_000),
        ];
        sessions.extend((0..24).map(|n| fixture(Tool::Codex, &format!("extra-{n}"), 100)));
        let index = crate::session_history::SessionIndex::new(sessions, Default::default());
        let find = |tool, id: &str| {
            index
                .rows
                .iter()
                .position(|row| row.session.tool == tool && row.session.id == id)
                .unwrap()
        };
        let codex = find(Tool::Codex, "shared-id");
        let claude = find(Tool::Claude, "shared-id");
        let inserted = find(Tool::Codex, "refresh-id");
        let unknown = find(Tool::Reasonix, "unknown-id");
        let extra: Vec<_> = (0..24)
            .map(|n| find(Tool::Codex, &format!("extra-{n}")))
            .collect();
        let mut view = SessionView {
            index: Some(index),
            matches: vec![codex, claude],
            max_tokens: 340,
            ..Default::default()
        };
        let models = ModelSettings::open(dir.path(), dir.path());
        let frame = |view: &mut SessionView, width, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 360.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= 1.2;
                    }
                    let scope = (SessionRange::AllDates, day);
                    if let Some(position) = view.selected {
                        view.detail(ui, position, &models, currency, scope);
                    } else {
                        view.list(ui, &models.aliases, currency, scope);
                    }
                },
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let row_button = |tree: &TreeUpdate, provider: &str, count: &str| {
            let (id, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::Button
                        && node.label().is_some_and(|label| {
                            label.starts_with(provider)
                                && label.contains("shared-id")
                                && label.contains(count)
                        })
                })
                .expect("session button");
            (*id, node.bounds().unwrap())
        };
        let action = |target_node, action| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })
        };
        let original = frame(&mut view, 900.0, vec![]);
        let (codex_id, _) = row_button(&original, "Codex", "340 tokens");
        let (claude_id, _) = row_button(&original, "Claude", "290 tokens");
        assert_ne!(codex_id, claude_id);
        let focused = frame(&mut view, 900.0, vec![action(codex_id, Action::Focus)]);
        assert_eq!(focused.focus, codex_id);
        view.matches = vec![inserted, claude, codex, unknown];
        view.max_tokens = 400;
        detail_tokens::configure(&ctx, true, crate::desktop_ui::Units::Western);
        let refreshed = frame(&mut view, 212.5, vec![]);
        let (id, rect) = row_button(&refreshed, "Codex", "340 tokens");
        assert_eq!(id, codex_id);
        assert_eq!(refreshed.focus, codex_id);
        assert!(rect.x0 >= 0.0 && rect.x1 <= 212.5, "{rect:?}");
        assert!(refreshed.nodes.iter().any(|(_, node)| {
            node.role() == Role::Button
                && node.label().is_some_and(|label| {
                    label.contains("unknown-id") && label.contains("Tokens unavailable")
                })
        }));
        frame(&mut view, 212.5, vec![action(codex_id, Action::Click)]);
        assert_eq!(view.selected, Some(codex));

        view.matches = extra;
        view.matches.extend([inserted, claude, codex, unknown]);
        frame(
            &mut view,
            212.5,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(view.selected.is_none());
        assert_eq!(
            view.focus_result,
            Some((Tool::Codex, "shared-id".to_owned()))
        );
        let restored = frame(&mut view, 212.5, vec![]);
        assert_eq!(restored.focus, codex_id);
        let (id, bounds) = row_button(&restored, "Codex", "340 tokens");
        assert_eq!(id, codex_id);
        assert!(bounds.y0 >= 0.0 && bounds.y1 <= 360.0, "{bounds:?}");

        view.range = SessionRange::AllDates;
        let mut unknown_color = egui::Color32::TRANSPARENT;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            unknown_color = Palette::workspace(ui).tool_color(Tool::Reasonix);
            view.results_ui(ui, day, &models, currency, &Arc::default());
        });
        assert_eq!(view.max_tokens, 400);
        assert!(!output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::epaint::Shape::Rect(rect) if rect.fill == unknown_color)
        }));
        output.textures_delta.clear();
    }

    /// The sessions and the pages of a test agree on it, also when a day starts meanwhile.
    fn today() -> NaiveDate {
        static TODAY: std::sync::OnceLock<NaiveDate> = std::sync::OnceLock::new();
        *TODAY.get_or_init(|| Local::now().date_naive())
    }

    /// A session at noon today, or as many days before.
    fn sample(tool: Tool, id: &str, days: u64, models: &[(&str, u64)]) -> Session {
        use chrono::TimeZone;
        let day = today() - chrono::Days::new(days);
        let noon = day.and_hms_opt(12, 0, 0).unwrap();
        let noon = Local.from_local_datetime(&noon).single().unwrap();
        let count = |input| Tokens {
            input,
            ..Default::default()
        };
        Session {
            tool,
            id: id.to_owned(),
            last_active_ms: Some(noon.timestamp_millis()),
            tokens: count(models.iter().map(|(_, tokens)| tokens).sum()),
            models: models
                .iter()
                .map(|(name, tokens)| ((*name).to_owned(), count(*tokens)))
                .collect(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: Some(6),
            metadata: Default::default(),
        }
    }

    /// Draws a session page without a window and keeps what it showed.
    struct Page {
        ctx: egui::Context,
        models: ModelSettings,
        currency: currency::Display,
        recent: Arc<[HomeSession]>,
        view: SessionView,
        _folder: tempfile::TempDir,
    }

    impl Page {
        fn new(sessions: Vec<Session>, sources: crate::transcripts::Sources) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            let mut view = SessionView {
                range: SessionRange::AllDates,
                ..Default::default()
            };
            view.update(Ok(SessionIndex::new(sessions, sources)));
            Self {
                ctx,
                models: ModelSettings::open(folder.path(), folder.path()),
                currency: currency::Settings::open(folder.path()).display(),
                recent: Arc::default(),
                view,
                _folder: folder,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let size = egui::vec2(340.0, 550.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                self.view
                    .results_ui(ui, today(), &self.models, self.currency, &self.recent);
            });
            output.textures_delta.clear();
            output
        }

        /// The accessible names of the buttons, from the top.
        fn names(&mut self) -> Vec<(egui::accesskit::NodeId, String)> {
            let tree = self.frame(vec![]).platform_output.accesskit_update;
            let nodes = tree.unwrap().nodes.into_iter();
            let buttons = nodes.filter(|(_, node)| node.role() == egui::accesskit::Role::Button);
            buttons
                .filter_map(|(id, node)| Some((id, node.label()?.to_owned())))
                .collect()
        }

        fn name(&mut self, part: &str) -> String {
            let names = self.names();
            let found = names.iter().find(|(_, name)| name.contains(part));
            found
                .unwrap_or_else(|| panic!("{part:?} in {names:?}"))
                .1
                .clone()
        }

        fn click(&mut self, part: &str) {
            use egui::accesskit::{Action, ActionRequest, TreeId};
            let (target_node, _) = self
                .names()
                .into_iter()
                .find(|(_, name)| name.contains(part))
                .unwrap();
            self.frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })]);
        }

        fn escape(&mut self) {
            self.frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        fn texts(&mut self) -> Vec<String> {
            let shapes = self.frame(vec![]).shapes.into_iter();
            shapes
                .filter_map(|draw| match draw.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }
    }

    fn setup(model: &str, effort: &str) -> Setup {
        Setup {
            model: Some(model.to_owned()),
            effort: Some(effort.to_owned()),
        }
    }

    #[test]
    fn sessions_named_by_their_project_show_their_ids() {
        let now = Utc::now().timestamp_millis();
        let sessions = (0..60_i64).map(|place| {
            let mut session = sample(Tool::Codex, &format!("id-{place}"), 0, &[("gpt-5.5", 50)]);
            session.last_active_ms = Some(now - place);
            session.projects = ["harbor-web".into()].into();
            if place % 3 == 0 {
                session.metadata.title = Some(format!("Task {place}"));
            }
            session
        });
        let mut page = Page::new(sessions.collect(), Default::default());
        let texts = page.texts();
        for (label, shown) in [("id-1", true), ("id-2", true), ("id-3", false)] {
            assert_eq!(texts.iter().any(|text| text == label), shown, "{texts:?}");
        }
        for (target, title) in [
            ("id-59", "harbor-web"),
            ("id-30", "Task 30"),
            ("id-0", "Task 0"),
        ] {
            page.view.focus_result = Some((Tool::Codex, target.to_owned()));
            page.frame(vec![]);
            let tree = page.frame(vec![]).platform_output.accesskit_update.unwrap();
            let mut rows: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.label().is_some_and(|name| name.contains("tokens")))
                .map(|(id, node)| (*id, node.label().unwrap(), node.bounds().unwrap()))
                .collect();
            rows.sort_by(|a, b| a.2.y0.total_cmp(&b.2.y0));
            let focused = rows.iter().find(|(id, ..)| *id == tree.focus).unwrap();
            assert!(focused.1.starts_with(title), "{}", focused.1);
            assert!(
                focused.2.y0 >= 0.0 && focused.2.y1 <= 550.5,
                "{:?}",
                focused.2
            );
            let gaps: Vec<_> = rows
                .windows(2)
                .map(|pair| pair[1].2.y0 - pair[0].2.y1)
                .collect();
            assert!(
                gaps.iter().all(|gap| (gap - gaps[0]).abs() < 0.1),
                "{gaps:?}"
            );
        }
    }

    #[test]
    fn a_row_ends_two_points_before_the_list() {
        let shelf = sample(Tool::Claude, "shelf", 0, &[("claude-opus-4-6", 900)]);
        let output = Page::new(vec![shelf], Default::default()).frame(vec![]);
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        let row = nodes
            .iter()
            .find(|(_, node)| node.label().is_some_and(|name| name.contains("900 tokens")));
        let edge = row.unwrap().1.bounds().unwrap().x1 as f32;
        let ends = output.shapes.iter().filter_map(|draw| match &draw.shape {
            egui::Shape::Text(text) => Some(text.pos.x + text.galley.rect.right()),
            _ => None,
        });
        let end = ends.fold(0.0, f32::max);
        assert!(
            (edge - 2.0 - end).abs() <= 0.5,
            "{end} in a row that ends at {edge}"
        );
    }

    #[test]
    fn rows_show_live_context_speed_and_the_latest_model() {
        let now = Utc::now();
        let mut busy = sample(
            Tool::Claude,
            "busy",
            0,
            &[("claude-opus-4-6", 900), ("claude-haiku-4-5", 100)],
        );
        busy.last_active_ms = Some(now.timestamp_millis());
        busy.metadata.title = Some("Sort the shelves".into());
        busy.metadata.timed.timed_output_tokens = 600;
        busy.metadata.timed.total_duration_ms = 2000;
        let mut asked = sample(Tool::Codex, "asked", 0, &[("gpt-5.5", 50)]);
        asked.last_active_ms = busy.last_active_ms;
        asked.projects = ["harbor-web".into()].into();
        let mut old = sample(Tool::Pi, "old", 3, &[("glm-5", 70)]);
        old.metadata.title = Some("Count the crates".into());
        let mut ended = sample(Tool::Codex, "ended", 0, &[("gpt-5.5", 40)]);
        ended.last_active_ms = busy.last_active_ms;
        ended.metadata.title = Some("Paint the gate".into());
        let live = |state, tokens| crate::session_activity::Live {
            state,
            context: Some(Context {
                tokens,
                window: 200_000,
            }),
            cache: Some(crate::session_activity::PromptCache {
                used_ms: now.timestamp_millis() - 1_000,
                seconds: 300,
            }),
            ..Default::default()
        };
        // Transcripts spell a model in full, while the scanner shortens it.
        let recent = [
            HomeSession::fixture(
                &busy,
                setup("claude-haiku-4.5-20251001", "high"),
                live(State::Running, 150_000),
            ),
            HomeSession::fixture(
                &asked,
                setup("gpt-5.5", "low"),
                live(State::Waiting, 60_000),
            ),
            HomeSession::fixture(
                &ended,
                Setup::default(),
                crate::session_activity::Live {
                    finished: true,
                    ..live(State::Idle, 20_000)
                },
            ),
        ];
        let mut page = Page::new(vec![busy, asked, old, ended], Default::default());
        page.recent = recent.into();
        let busy = page.name("Sort the shelves");
        assert!(busy.contains("Claude · Running · 1,000 tokens"), "{busy}");
        assert!(busy.contains("6 calls · 300 tok/s"), "{busy}");
        assert!(busy.contains("75% of context used"), "{busy}");
        assert!(page.name("harbor-web").contains("Waiting for you"));
        // A finished turn keeps its context here. Only Home marks it.
        let ended = page.name("Paint the gate");
        assert!(ended.contains("10% of context used"), "{ended}");
        assert!(!ended.contains("Finished"), "{ended}");
        let texts = page.texts();
        for label in [
            "claude-haiku-4-5 +1 · high",
            "gpt-5.5 · low",
            "Pi · glm-5",
            "75%",
            "30%",
        ] {
            assert!(
                texts.iter().any(|text| text == label),
                "{label} in {texts:?}"
            );
        }
        let day = today() - chrono::Days::new(3);
        let date = day.format("%m/%d 12:00").to_string();
        assert!(
            texts.iter().any(|text| text.starts_with(&date)),
            "{texts:?}"
        );

        // The gauge can count what is left instead.
        session_settings::set(&page.ctx, true, true);
        let busy = page.name("Sort the shelves");
        assert!(busy.contains("25% context left"), "{busy}");
        session_settings::set(&page.ctx, true, false);

        page.view.range = SessionRange::Yesterday;
        page.view.invalidate_results();
        page.view.period = None;
        assert!(!page.texts().iter().any(|text| text.contains('%')));
    }

    #[test]
    fn without_titles_a_row_names_its_tool_and_model_instead_of_the_project() {
        let mut session = sample(Tool::Codex, "asked-again", 0, &[("gpt-5.5", 50)]);
        session.projects = ["harbor-web".into()].into();
        let mut page = Page::new(vec![session], Default::default());
        assert!(page.texts().iter().any(|text| text == "harbor-web"));
        page.view.index.as_mut().unwrap().rows[0].title_hidden = true;
        let texts = page.texts();
        assert!(!texts.iter().any(|text| text == "harbor-web"), "{texts:?}");
        let ids = texts.iter().filter(|text| text.contains("asked-again"));
        assert_eq!(ids.count(), 1, "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "Codex · gpt-5.5"),
            "{texts:?}"
        );
    }

    #[test]
    fn the_context_meter_turns_to_caution_and_low() {
        for dark in [true, false] {
            let palette = Palette::for_dark(dark);
            assert_eq!(context_color(31, palette), None);
            let caution = context_color(30, palette).unwrap();
            assert_eq!(context_color(11, palette), Some(caution));
            assert_eq!(context_color(10, palette), Some(palette.warning));
            assert_eq!(context_color(0, palette), Some(palette.warning));
            assert_ne!(caution, palette.warning);
        }
    }

    #[test]
    fn a_group_row_opens_its_sessions_and_leads_back() {
        let child = |id: &str, tokens, title: &str| {
            let mut session = sample(Tool::Codex, id, 0, &[("gpt-5.5", tokens)]);
            session.metadata.parent = Some("root".into());
            session.metadata.title = Some(title.into());
            session
        };
        let mut root = sample(Tool::Codex, "root", 0, &[("gpt-5.5", 100)]);
        root.metadata.title = Some("Plan the harbor".into());
        let review = sample(Tool::Codex, "review", 0, &[("gpt-5.5-mini", 7)]);
        let sources = [(
            (Tool::Codex, "review".to_owned()),
            crate::transcripts::SessionSource {
                review: true,
                ..Default::default()
            },
        )];
        let mut running = child("child-a", 20, "Read the charts");
        running.last_active_ms = Some(Utc::now().timestamp_millis());
        let live = crate::session_activity::Live {
            state: State::Running,
            ..Default::default()
        };
        let recent = HomeSession::fixture(&running, Setup::default(), live);
        let sessions = vec![root, running, child("child-b", 30, "Check depths"), review];
        let mut page = Page::new(sessions, sources.into());
        page.recent = [recent].into();

        let family = page.name("Plan the harbor");
        assert!(family.contains("Running · 150 tokens"), "{family}");
        assert!(family.contains("2 subagents"), "{family}");
        assert!(page.name("Codex Auto Review").contains("1 background runs"));
        assert_eq!(page.view.matches.len(), 2);

        page.click("Plan the harbor");
        let texts = page.texts();
        for label in ["Total tokens", "150", "Main session", "Subagent · 2"] {
            assert!(
                texts.iter().any(|text| text == label),
                "{label} in {texts:?}"
            );
        }
        assert!(page.name("Read the charts").contains("Running"));
        page.click("Check depths");
        assert_eq!(page.view.selected, Some(2));
        page.name("Check depths — Back to Plan the harbor");
        page.escape();
        assert!(page.view.selected.is_none());
        page.name("Plan the harbor — Back to Sessions");
        page.escape();
        assert!(page.view.group.is_none());
        page.name("Codex Auto Review");

        // A refresh that removes the group closes its page.
        page.click("Plan the harbor");
        assert!(page.view.group.is_some());
        let alone = vec![sample(Tool::Codex, "root", 0, &[("gpt-5.5", 100)])];
        page.view
            .update(Ok(SessionIndex::new(alone, Default::default())));
        page.frame(vec![]);
        assert!(page.view.group.is_none());
    }

    #[test]
    fn a_selected_tool_shows_its_share_and_cost() {
        let mut codex = sample(Tool::Codex, "codex", 0, &[("gpt-5.5", 2)]);
        codex.local_cost.usd = 1.25;
        let claude = sample(Tool::Claude, "claude", 0, &[("claude-opus-4-6", 998)]);
        let mut page = Page::new(vec![codex, claude], Default::default());
        page.view.tool = Some(Tool::Codex);
        let texts = page.texts();
        for label in ["Codex subtotal", "<1% of total", "2", "$1.25"] {
            assert!(
                texts.iter().any(|text| text == label),
                "{label} in {texts:?}"
            );
        }
    }

    fn many_sessions() -> Page {
        let sessions = (0..5_000_u64).map(|number| {
            let models = [("gpt-5.5", number + 1), ("gpt-5.5-mini", 5)];
            let id = format!("generated-{number}");
            let mut session = sample(Tool::Codex, &id, number / 100, &models);
            session.metadata.title = Some(format!("Session {number}"));
            if number % 5 != 0 {
                session.metadata.parent = Some(format!("generated-{}", number - number % 5));
            }
            session
        });
        Page::new(sessions.collect(), Default::default())
    }

    #[test]
    fn five_thousand_sessions_draw_only_what_is_visible_and_stay_quiet() {
        let mut page = many_sessions();
        for _ in 0..3 {
            page.frame(vec![]);
        }
        assert_eq!(page.view.matches.len(), 1_000);
        assert!(page.names().len() < 30);
        // The list, its groups and the live rows are kept until the data changes.
        page.view.matches.truncate(900);
        let output = page.frame(vec![]);
        assert_eq!(page.view.matches.len(), 900);
        let wait = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(wait, Duration::MAX, "a quiet list must not wake the app");
    }

    #[test]
    #[ignore = "use --release and --ignored --nocapture for the list timing"]
    fn time_five_thousand_sessions() {
        let mut page = many_sessions();
        let start = std::time::Instant::now();
        page.frame(vec![]);
        eprintln!("first frame: {:?}", start.elapsed());
        let start = std::time::Instant::now();
        for _ in 0..500 {
            page.frame(vec![]);
        }
        eprintln!("later frames: {:?} each", start.elapsed() / 500);
        page.view.invalidate_results();
        page.view.search.query = "session 49".into();
        let start = std::time::Instant::now();
        page.frame(vec![]);
        eprintln!("search: {:?}", start.elapsed());
    }

    #[test]
    fn pre_usage_activity_stays_out_of_totals_and_yields_to_the_recorded_row() {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId, TreeUpdate};

        const ID: &str = "990e64b1-34cd-4188-9d9c-c0938e23ef10";
        const HIDDEN_ID: &str = "0000-hidden-registry-key";
        let dir = tempfile::tempdir().unwrap();
        let models = ModelSettings::open(dir.path(), dir.path());
        let currency = currency::Settings::open(dir.path()).display();
        let now = Local::now();
        let day = now.date_naive();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut view = SessionView {
            range: SessionRange::Today,
            ..Default::default()
        };
        let index =
            |sessions| crate::session_history::SessionIndex::new(sessions, Default::default());
        view.update(Ok(index(vec![])));
        let mut live = ClaudeProcessSession::fixture(State::Waiting, now.timestamp_millis());
        live.source.title = Some("Inventory aisle review".to_owned());
        view.set_claude_processes(BTreeMap::from([(ID.to_owned(), live.clone())]));
        let frame = |view: &mut SessionView, events| {
            let mut count = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 390.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    count = view.results_ui(ui, day, &models, currency, &Arc::default());
                },
            );
            output.textures_delta.clear();
            (count, output.platform_output.accesskit_update.unwrap())
        };
        let draw = |view: &mut SessionView| frame(view, vec![]);
        let find = |tree: &TreeUpdate, phrase: &str| {
            tree.nodes.iter().find_map(|(id, node)| {
                (node.role() == Role::Button
                    && node.label().is_some_and(|label| label.contains(phrase)))
                .then_some(*id)
            })
        };

        let (count, pending) = draw(&mut view);
        assert_eq!(count, Some(1));
        let pending_id = find(&pending, "Waiting for you · Tokens unavailable").unwrap();
        assert_eq!(find(&pending, "Inventory aisle review"), Some(pending_id));
        assert_eq!(view.period.as_ref().unwrap().2.total.tokens, 0);
        assert!(view.index.as_ref().unwrap().rows.is_empty());
        let (_, focused) = frame(
            &mut view,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: pending_id,
                data: None,
            })],
        );
        assert_eq!(focused.focus, pending_id);

        let mut processes = BTreeMap::from([
            (ID.to_owned(), live),
            (
                HIDDEN_ID.to_owned(),
                ClaudeProcessSession::fixture(State::Waiting, now.timestamp_millis()),
            ),
        ]);
        processes.extend((0..13).map(|num| {
            (
                format!("0000-generated-{num}"),
                ClaudeProcessSession::fixture(State::Waiting, now.timestamp_millis()),
            )
        }));
        view.set_claude_processes(processes);
        let (count, with_hidden_id) = draw(&mut view);
        assert_eq!(count, Some(15));
        assert_eq!(with_hidden_id.focus, pending_id);
        assert!(find(&with_hidden_id, HIDDEN_ID).is_none());
        view.search.query = HIDDEN_ID.into();
        view.invalidate_results();
        let (count, empty) = draw(&mut view);
        assert_eq!(count, Some(0));
        let message = format!("No sessions match “{HIDDEN_ID}”");
        assert!(
            empty.nodes.iter().any(|(_, node)| {
                [node.label(), node.value()].contains(&Some(message.as_str()))
            })
        );
        frame(
            &mut view,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: find(&empty, "Clear search").unwrap(),
                data: None,
            })],
        );
        assert_eq!(draw(&mut view).0, Some(15));
        assert!(view.search.focus && view.search.query.is_empty());
        view.search.query = "aisle CLAUDE code inventory".into();
        view.invalidate_results();
        assert_eq!(draw(&mut view).0, Some(1));

        for range in [
            SessionRange::Today,
            SessionRange::Yesterday,
            SessionRange::ThisWeek,
            SessionRange::Last7Days,
            SessionRange::ThisMonth,
            SessionRange::Last30Days,
            SessionRange::AllDates,
        ] {
            view.range = range;
            let expected = if range == SessionRange::Yesterday {
                0
            } else {
                15
            };
            assert_eq!(
                view.pending_claude(day, now.timestamp_millis()).count(),
                expected,
                "{range:?}"
            );
        }

        view.range = SessionRange::Yesterday;
        view.invalidate_results();
        let (count, previous_day) = draw(&mut view);
        assert_eq!(count, Some(0));
        assert!(find(&previous_day, "Waiting for you · Tokens unavailable").is_none());
        view.range = SessionRange::Today;
        view.invalidate_results();

        view.search.query = "only-this-unmatched-query".into();
        assert_eq!(draw(&mut view).0, Some(0));
        view.search.query = "inventory aisle".into();
        view.invalidate_results();
        assert_eq!(draw(&mut view).0, Some(1));
        view.search.query = "990e64b1".into();
        view.invalidate_results();
        assert_eq!(draw(&mut view).0, Some(1));

        view.update(Ok(index(vec![Session {
            tool: Tool::Claude,
            id: ID.to_owned(),
            last_active_ms: Some(now.timestamp_millis()),
            tokens: Tokens {
                input: 65,
                ..Tokens::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: Some(1),
            metadata: Default::default(),
        }])));
        let (count, recorded) = draw(&mut view);
        assert_eq!(count, Some(1));
        assert_eq!(
            find(&recorded, "Waiting for you · 65 tokens"),
            Some(pending_id)
        );
        assert!(find(&recorded, "Waiting for you · Tokens unavailable").is_none());
        assert_eq!(view.period.as_ref().unwrap().2.total.tokens, 65);
    }

    #[test]
    fn reply_prices_say_when_part_of_the_cost_is_unknown() {
        let fixture = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(fixture.path()).display();
        for (price, partial, expected) in [
            ((Some(0.25), 0), false, Some("$0.25")),
            ((Some(0.25), 0), true, Some("$0.25 partial")),
            (
                (Some(0.25), 100),
                false,
                Some("$0.25 + 100 unpriced tokens"),
            ),
            ((None, 100), false, Some("— (100 unpriced tokens)")),
            ((None, 0), false, None),
        ] {
            assert_eq!(
                detail_price_text(Language::English, currency, price, partial).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn reply_tokens_and_prices_share_a_visible_right_edge_in_both_themes() {
        let fixture = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(fixture.path()).display();
        let mut turn = crate::transcripts::Turn::default();
        turn.input = 100;
        turn.model = Some("generated-unpriced-model".into());
        turn.tools = vec!["Read".into(), "Search".into(), "Review inventory".into()];
        let mut detailed = crate::transcripts::Turn::default();
        detailed.input = 12_345_678;
        detailed.output = 234_567;
        detailed.cache_read = 555_555;
        detailed.reasoning = 2_931;
        let priced =
            detail_price_text(Language::English, currency, (Some(0.0016), 0), false).unwrap();
        let long =
            "999,999,999.999999 USD for recorded turns and 999,999 unpriced tokens ".repeat(8);
        for turn in [&turn, &detailed] {
            let unpriced =
                detail_price_text(Language::English, currency, (None, turn.total()), false)
                    .unwrap();
            let mixed = detail_price_text(
                Language::English,
                currency,
                (Some(12345.678901), 987_654_321),
                false,
            )
            .unwrap();
            let expected_total = Language::English.count(turn.total());
            let expected_counts = reply_counts(Language::English, turn, |tokens| {
                Language::English.count(tokens)
            });
            for theme in [egui::ThemePreference::Light, egui::ThemePreference::Dark] {
                for width in [340.0, 900.0] {
                    for price in [
                        Some(unpriced.as_str()),
                        Some(priced.as_str()),
                        Some(mixed.as_str()),
                        Some(long.as_str()),
                        None,
                    ] {
                        let ctx = egui::Context::default();
                        ctx.set_theme(theme);
                        let viewport =
                            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 390.0));
                        let mut output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(viewport),
                                ..Default::default()
                            },
                            |ui| {
                                let palette = Palette::workspace(ui);
                                reply_ui(
                                    ui,
                                    turn,
                                    1,
                                    price.map(|price| (price.to_owned(), "Generated reply price")),
                                    palette,
                                    &Aliases::default(),
                                );
                            },
                        );
                        output.textures_delta.clear();
                        let find = |value: &str| {
                            output.shapes.iter().find_map(|draw| {
                                let egui::epaint::Shape::Text(text) = &draw.shape else {
                                    return None;
                                };
                                (text.galley.text() == value).then(|| {
                                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                                    let clip = viewport.intersect(draw.clip_rect);
                                    assert!(
                                        clip.expand(0.5).contains_rect(rect),
                                        "{theme:?} at {width}, {value:?}: {rect:?} outside {clip:?}"
                                    );
                                    (rect, text.galley.elided)
                                })
                            })
                        };
                        let (total, _) = find(&expected_total).unwrap();
                        let (counts, counts_elided) = find(&expected_counts).unwrap();
                        assert!(!counts_elided, "{theme:?} at {width}, {expected_counts:?}");
                        let (title, _) = find("AI Reply #1").unwrap();
                        assert!(title.right() < total.left());
                        if let Some(price) = price {
                            let (cost, elided) = find(price).unwrap();
                            assert_eq!(elided, price == long, "{theme:?} at {width}, {price:?}");
                            assert!((total.right() - cost.right()).abs() <= 1.0);
                            assert!(total.bottom() <= cost.top());
                            assert!(counts.right() < cost.left() || cost.top() >= counts.bottom());
                            if elided {
                                assert!(cost.top() >= counts.bottom());
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn wrapped_reply_keeps_counts_focus_and_leaves_room_for_the_next_reply() {
        use crate::transcripts::{PromptGroup, Turn};
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        detail_tokens::configure(&ctx, true, crate::desktop_ui::Units::Western);
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let mut first = Turn::default();
        first.input = 12_345_678;
        first.output = 234_567;
        first.cache_read = 555_555;
        first.reasoning = 2931;
        first.time = chrono::DateTime::from_timestamp(1_700_000_000, 0);
        first.model = Some("fixture-model".into());
        first.reported_cost = Some(12345.6789);
        first.tools = vec!["Read".into(), "Compare inventory".into()];
        let counts = reply_counts(Language::English, &first, |tokens| {
            Language::English.count(tokens)
        });
        let price = detail_price_text(Language::English, currency, (first.reported_cost, 0), false)
            .unwrap();
        let mut second = Turn::default();
        second.input = 13;
        let turns = Turns {
            canonical_session_id: None,
            total: first.total() + second.total(),
            rows: vec![first, second],
            groups: vec![PromptGroup {
                title: Some("Generated prompt".into()),
                replies: 0..2,
                reply_count: 2,
                started_at: None,
            }],
            complete: true,
        };
        let session = Session {
            tool: Tool::Pi,
            id: "generated-reply-session".into(),
            last_active_ms: None,
            tokens: Tokens {
                input: turns.total.try_into().unwrap(),
                ..Default::default()
            },
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        let mut groups = PromptRows::default();
        groups.prepare(
            &turns,
            (&session, SessionRange::AllDates),
            (SessionRange::AllDates, day),
            false,
        );
        groups.toggle(0, &turns);
        let text_scale = std::cell::Cell::new(1.2);
        let mut frame = |width, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= text_scale.get();
                    }
                    show_turns(
                        ui,
                        &turns,
                        &session,
                        &Aliases::default(),
                        currency,
                        &mut groups,
                    );
                },
            );
            detail_tokens::finish_frame(&ctx);
            output.textures_delta.clear();
            output
        };
        let wide = frame(900.0, vec![]);
        let tree = wide.platform_output.accesskit_update.unwrap();
        let (counts_id, _) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(counts.as_str()))
            .expect("token breakdown button");
        let focus = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: *counts_id,
            data: None,
        });
        let wide_focused = frame(900.0, vec![focus]);
        assert_eq!(
            wide_focused.platform_output.accesskit_update.unwrap().focus,
            *counts_id
        );
        let narrow = frame(235.0, vec![]);
        assert_eq!(
            narrow.platform_output.accesskit_update.unwrap().focus,
            *counts_id
        );
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame(235.0, vec![enter]);
        let exact = frame(235.0, vec![]);
        let position = |matches: &dyn Fn(&str) -> bool| {
            exact.shapes.iter().find_map(|draw| {
                let egui::epaint::Shape::Text(text) = &draw.shape else {
                    return None;
                };
                matches(text.galley.text()).then(|| text.galley.rect.translate(text.pos.to_vec2()))
            })
        };
        let cost = position(&|text| text == price).expect("first reply price");
        let count = position(&|text| text == counts).expect("first reply exact counts");
        let metadata =
            position(&|text| text.contains("Compare inventory")).expect("first reply tools");
        let next = position(&|text| text == "AI Reply #2").expect("second reply header");
        assert!(count.bottom() <= cost.top());
        assert!(count.bottom() <= metadata.top());
        assert!(metadata.right() < cost.left());
        assert!(metadata.bottom() <= next.top());
        assert_eq!(
            exact.platform_output.accesskit_update.unwrap().focus,
            *counts_id
        );
        for scale in [1.0, 1.1] {
            text_scale.set(scale);
            frame(235.0, vec![]);
            frame(900.0, vec![]);
        }
        let before_click = frame(235.0, vec![]);
        let prompt = before_click
            .shapes
            .iter()
            .find_map(|draw| {
                let egui::epaint::Shape::Text(text) = &draw.shape else {
                    return None;
                };
                text.galley
                    .text()
                    .contains("Generated prompt")
                    .then(|| text.galley.rect.center() + text.pos.to_vec2())
            })
            .expect("prompt disclosure text");
        let click = |pressed| egui::Event::PointerButton {
            pos: prompt,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(235.0, vec![egui::Event::PointerMoved(prompt)]);
        frame(235.0, vec![click(true)]);
        frame(235.0, vec![click(false)]);
        let collapsed = frame(235.0, vec![]);
        let has_reply = |output: &egui::FullOutput| {
            output.shapes.iter().any(|draw| {
            matches!(&draw.shape, egui::epaint::Shape::Text(text) if text.galley.text() == "AI Reply #1")
        })
        };
        assert!(
            !has_reply(&collapsed),
            "pointer click should collapse the prompt"
        );
        let tree = collapsed.platform_output.accesskit_update.unwrap();
        let (id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.label() == Some("Generated prompt")
                    && node.role() == egui::accesskit::Role::Button
            })
            .expect("named prompt disclosure");
        assert_eq!(node.is_expanded(), Some(false));
        let focused = frame(
            235.0,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: *id,
                data: None,
            })],
        );
        assert_eq!(focused.platform_output.accesskit_update.unwrap().focus, *id,);
        frame(
            235.0,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            has_reply(&frame(235.0, vec![])),
            "Enter should expand the prompt"
        );
    }

    fn controls(ui: &mut Ui, view: &mut SessionView) {
        let headline = Headline {
            tokens: Some(123_456_789_012),
            cost: Ok((123_456.123_456, 1)),
            devices: Default::default(),
        };
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        headline.show(ui, Period::Today, None, currency, |ui| view.actions(ui));
        view.search_controls(ui);
    }

    #[test]
    fn search_and_sort_stay_named_and_available_when_price_wraps() {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId, TreeUpdate};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut view = SessionView::default();
        let mut frame = |width, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= 1.2;
                    }
                    controls(ui, &mut view);
                },
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let button = |tree: &TreeUpdate, label| {
            let (id, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
                .unwrap_or_else(|| panic!("Missing button {label}"));
            (
                *id,
                node.bounds().expect("button bounds"),
                node.is_expanded(),
            )
        };
        let click = |target_node| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })
        };
        let wide = frame(900.0, vec![]);
        let (search, _, expanded) = button(&wide, "Search sessions");
        assert_eq!(expanded, Some(false));
        let (sort, _, _) = button(&wide, "Newest");
        let narrow = frame(212.5, vec![]);
        let (narrow_search, search_rect, _) = button(&narrow, "Search sessions");
        let (narrow_sort, sort_rect, _) = button(&narrow, "Newest");
        assert_eq!((narrow_search, narrow_sort), (search, sort));
        assert!(
            sort_rect.x1 <= search_rect.x0 && search_rect.x1 <= 212.5,
            "sort {sort_rect:?}, search {search_rect:?}"
        );
        frame(212.5, vec![click(sort)]);
        let opened = frame(212.5, vec![click(search)]);
        assert_eq!(button(&opened, "Search sessions").2, Some(true));
        assert_eq!(button(&opened, "Most tokens").0, sort);
    }

    #[test]
    fn the_tool_filter_names_each_logo_and_a_second_press_shows_every_tool() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let today = Local::now().date_naive();
        let mut period =
            SessionIndex::new(vec![], Default::default()).period(SessionRange::Today, today);
        for tool in [Tool::Codex, Tool::Claude, Tool::Gemini] {
            period.tools[tool.index()] = Some(Default::default());
        }
        let mut view = SessionView {
            period: Some((today, SessionRange::Today, period)),
            ..Default::default()
        };
        view.range = SessionRange::Today;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(340.0, 60.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| view.tool_filters(ui));
            output.textures_delta.clear();
            let update = output.platform_output.accesskit_update.unwrap();
            let buttons: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
                .map(|(_, node)| (node.label().unwrap().to_owned(), node.bounds().unwrap()))
                .collect();
            (buttons, view.tool)
        };
        let (mut buttons, _) = frame(vec![]);
        buttons.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
        let names: Vec<_> = buttons.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["All", "Claude", "Codex", "Gemini CLI"]);
        let codex = buttons[2].1;
        assert_eq!((codex.width(), codex.height()), (26.0, 28.0));
        let codex = egui::pos2(codex.x0 as f32 + 13.0, codex.y0 as f32 + 14.0);
        for (offset, chosen) in [(0.0, Some(Tool::Codex)), (1.0, None)] {
            let pos = codex + egui::vec2(offset, 0.0);
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            assert_eq!(frame(vec![]).1, chosen);
        }
    }

    #[test]
    fn escape_clears_search_then_returns_focus_to_the_toggle() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut view = SessionView {
            search: super::super::SearchField {
                query: "fixture session".into(),
                focus: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let frame = |view: &mut SessionView, raw| {
            let mut output = ctx.run_ui(raw, |ui| controls(ui, view));
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let escape = || egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let opened = frame(&mut view, egui::RawInput::default());
        let (button, _) = opened
            .nodes
            .iter()
            .find(|(_, node)| node.is_expanded() == Some(true))
            .expect("expanded search button");
        assert!(view.search.open);
        frame(&mut view, escape());
        assert!(view.search.open && view.search.query.is_empty());
        frame(&mut view, egui::RawInput::default());
        let closed = frame(&mut view, escape());
        assert!(!view.search.open);
        assert_eq!(closed.focus, *button);
        assert!(
            closed
                .nodes
                .iter()
                .any(|(id, node)| id == button && node.is_expanded() == Some(false))
        );
    }
}

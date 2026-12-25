use crate::session_history::SessionRange;
use crate::transcripts::{Operation, PromptGroup, Turn, Turns};
use crate::usage::{Session, Tool};
use chrono::{DateTime, Local, NaiveDate, Utc};
use std::collections::{BTreeMap, BTreeSet};

type View = (SessionRange, NaiveDate, bool);

#[derive(Clone)]
struct PromptKey {
    time: Option<DateTime<Utc>>,
    title: Option<String>,
    occurrence: usize,
}

impl PromptKey {
    fn new(group: &PromptGroup, occurrence: usize) -> Self {
        Self {
            time: group.started_at,
            title: group.title.clone(),
            occurrence,
        }
    }

    fn parts(&self) -> (Option<DateTime<Utc>>, Option<&str>, usize) {
        (self.time, self.title.as_deref(), self.occurrence)
    }
}

fn prompts_with_occurrence(turns: &Turns) -> impl Iterator<Item = (usize, &PromptGroup, usize)> {
    let mut counts = BTreeMap::new();
    turns
        .groups
        .iter()
        .enumerate()
        .map(move |(source, prompt)| {
            let count = counts
                .entry((prompt.started_at, prompt.title.as_deref()))
                .or_insert(0);
            let occurrence = *count;
            *count += 1;
            (source, prompt, occurrence)
        })
}

#[derive(PartialEq)]
struct ReplyKey {
    ordinal: usize,
    time: Option<DateTime<Utc>>,
    operation: Option<Operation>,
}

struct ScrollAnchor {
    view: View,
    prompt: PromptKey,
    reply: Option<ReplyKey>,
    offset_from_row: f32,
}

#[derive(Clone, Copy)]
pub(super) enum Row {
    Prompt(usize),
    Reply {
        group: usize,
        index: usize,
        number: usize,
    },
}

/// Where the prices of a session's replies come from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum ReplyPricing {
    /// The tool reports one cost for the whole session.
    #[default]
    Hidden,
    Unpriced,
    /// The tool recorded a cost with each reply.
    Reported,
    /// The session's cost, split by tokens. Some of its tokens may have no price.
    Share {
        per_token: f64,
        partial: bool,
    },
}

impl ReplyPricing {
    /// `tokens` is what the replies used. The session can have more, from its subagents or from
    /// replies that could not be read, and that part keeps its share of the cost.
    fn new(turns: &Turns, session: &Session, tokens: u128) -> Self {
        let cost = &session.local_cost;
        let tokens = tokens.max(session.total().into());
        match session.tool {
            Tool::Reasonix => Self::Hidden,
            Tool::OpenCode => Self::Reported,
            tool if tool.uses_pi_transcript()
                && turns.rows.iter().any(|row| row.reported_cost > Some(0.0)) =>
            {
                Self::Reported
            }
            _ if cost.unpriced > 0 && cost.usd <= 0.0 => Self::Unpriced,
            _ => Self::Share {
                per_token: cost.usd / tokens.max(1) as f64,
                partial: cost.unpriced > 0,
            },
        }
    }

    /// The reply's price, and its tokens that have none.
    pub(super) fn price(self, turn: &Turn) -> (Option<f64>, u128) {
        match (self, turn.reported_cost) {
            _ if turn.unavailable => (None, 0),
            (Self::Reported, None) => (None, turn.total()),
            (Self::Reported, reported) => (reported, 0),
            _ => self.share(turn.total()),
        }
    }

    fn share(self, tokens: u128) -> (Option<f64>, u128) {
        match self {
            Self::Hidden | Self::Reported => (None, 0),
            Self::Unpriced => (None, tokens),
            Self::Share { per_token, .. } => (Some(tokens as f64 * per_token), 0),
        }
    }
}

pub(super) struct Group {
    pub(super) source: usize,
    occurrence: usize,
    pub(super) replies: Vec<usize>,
    pub(super) reply_count: usize,
    pub(super) measured: bool,
    pub(super) unavailable: bool,
    pub(super) tokens: u128,
    pub(super) price: (Option<f64>, u128),
    pub(super) first_reply_at: Option<DateTime<Utc>>,
    pub(super) tool_count: usize,
}

#[derive(Default)]
pub(crate) struct PromptRows {
    pub(in crate::windows) open_on_load: bool,
    pub(super) groups: Vec<Group>,
    pub(super) rows: Vec<Row>,
    pub(super) pricing: ReplyPricing,
    /// The session's tokens in this range beyond its replies, and their price.
    pub(super) other: Option<(u128, (Option<f64>, u128))>,
    expanded: BTreeMap<usize, PromptKey>,
    scope: Option<View>,
    anchor: Option<ScrollAnchor>,
    restore_after_refresh: bool,
}

impl PromptRows {
    pub(in crate::windows) fn invalidate(&mut self) {
        self.scope = None;
    }

    pub(in crate::windows) fn keep_expanded_after(&mut self, latest: Option<&Turns>) {
        self.restore_after_refresh = latest.is_some() && self.anchor.is_some();
        if let Some(latest) = latest
            && !self.expanded.is_empty()
        {
            let keys: BTreeMap<_, _> = self
                .expanded
                .values()
                .map(|key| (key.parts(), key))
                .collect();
            self.expanded = prompts_with_occurrence(latest)
                .filter_map(|(source, prompt, occurrence)| {
                    keys.get(&(prompt.started_at, prompt.title.as_deref(), occurrence))
                        .map(|key| (source, (*key).clone()))
                })
                .collect();
        }
        self.invalidate();
    }

    pub(super) fn prepare(
        &mut self,
        turns: &Turns,
        (session, covers): (&Session, SessionRange),
        scope: (SessionRange, NaiveDate),
        order: bool,
    ) {
        let view = (scope.0, scope.1, order);
        if self.scope == Some(view) {
            return;
        }
        self.scope = Some(view);
        self.groups.clear();
        let within = |range: SessionRange| {
            let window = range.bounds(scope.1);
            move |turn: &Turn| {
                window.is_none_or(|(first, last)| {
                    turn.time.is_some_and(|time| {
                        (first..=last).contains(&time.with_timezone(&Local).date_naive())
                    })
                })
            }
        };
        let (shown, covered) = (within(scope.0), within(covers));
        let replies = turns.rows.iter().filter(|turn| covered(turn));
        let tokens = replies.map(Turn::total).sum();
        self.pricing = ReplyPricing::new(turns, session, tokens);
        self.other = u128::from(session.total())
            .checked_sub(tokens)
            .filter(|&other| other > 0 && covers == scope.0)
            .map(|other| (other, self.pricing.share(other)));
        for (source, group, occurrence) in prompts_with_occurrence(turns) {
            let replies: Vec<_> = group
                .replies
                .clone()
                .filter(|&index| shown(&turns.rows[index]))
                .collect();
            if replies.is_empty() {
                continue;
            }
            let records = || replies.iter().map(|&index| &turns.rows[index]);
            let assistant = || records().filter(|row| row.operation.is_none());
            let measured = || records().filter(|row| !row.unavailable);
            self.groups.push(Group {
                source,
                occurrence,
                reply_count: assistant().count(),
                measured: measured().next().is_some(),
                unavailable: records().any(|row| row.unavailable),
                tokens: measured().map(Turn::total).sum(),
                price: records().map(|row| self.pricing.price(row)).fold(
                    (None, 0),
                    |(sum, missing), (usd, unpriced)| {
                        let sum = usd.map(|usd| sum.unwrap_or(0.0) + usd).or(sum);
                        (sum, missing + unpriced)
                    },
                ),
                first_reply_at: records().filter_map(|row| row.time).min(),
                tool_count: records()
                    .flat_map(|row| &row.tools)
                    .collect::<BTreeSet<_>>()
                    .len(),
                replies,
            });
        }
        self.groups.sort_unstable_by(|left, right| {
            let time = right.first_reply_at.cmp(&left.first_reply_at);
            let tokens = right.tokens.cmp(&left.tokens);
            (if order {
                tokens.then(time)
            } else {
                time.then(tokens)
            })
            .then_with(|| right.source.cmp(&left.source))
        });
        if self.open_on_load
            && let Some(first) = self.groups.first()
        {
            self.open_on_load = false;
            self.expand(first.source, turns);
        }
        self.layout(turns);
    }

    fn layout(&mut self, turns: &Turns) {
        self.rows.clear();
        for (group_index, group) in self.groups.iter().enumerate() {
            self.rows.push(Row::Prompt(group_index));
            if self.expanded.contains_key(&group.source) {
                let mut number = 0;
                for &index in &group.replies {
                    number += usize::from(turns.rows[index].operation.is_none());
                    self.rows.push(Row::Reply {
                        group: group_index,
                        index,
                        number,
                    });
                }
            }
        }
    }

    pub(super) fn is_expanded(&self, source: usize) -> bool {
        self.expanded.contains_key(&source)
    }

    pub(super) fn toggle(&mut self, source: usize, turns: &Turns) {
        if self.expanded.remove(&source).is_none() {
            self.expand(source, turns);
        }
        self.layout(turns);
    }

    fn expand(&mut self, source: usize, turns: &Turns) {
        if let Some(group) = self.groups.iter().find(|group| group.source == source) {
            self.expanded.insert(
                source,
                PromptKey::new(&turns.groups[source], group.occurrence),
            );
        }
    }

    fn row_identity<'a>(
        &self,
        turns: &'a Turns,
        row: Row,
    ) -> (&'a PromptGroup, usize, Option<ReplyKey>) {
        let (group, index) = match row {
            Row::Prompt(group) => (group, None),
            Row::Reply { group, index, .. } => (group, Some(index)),
        };
        let group = &self.groups[group];
        let prompt = &turns.groups[group.source];
        let reply = index.map(|index| ReplyKey {
            ordinal: index - prompt.replies.start,
            time: turns.rows[index].time,
            operation: turns.rows[index].operation,
        });
        (prompt, group.occurrence, reply)
    }

    pub(super) fn remember_scroll(&mut self, turns: &Turns, offset: f32, height: f32, pitch: f32) {
        let Some(view) = self.scope.filter(|_| offset > 0.0) else {
            self.anchor = None;
            return;
        };
        let row = (offset / pitch).floor() as usize;
        let position = row + usize::from(offset - row as f32 * pitch >= height);
        let Some(&row) = self.rows.get(position) else {
            self.anchor = None;
            return;
        };
        let (prompt, occurrence, reply) = self.row_identity(turns, row);
        let offset_from_row = offset - position as f32 * pitch;
        if let Some(anchor) = &mut self.anchor
            && anchor.view == view
            && anchor.prompt.parts() == (prompt.started_at, prompt.title.as_deref(), occurrence)
            && anchor.reply == reply
        {
            anchor.offset_from_row = offset_from_row;
        } else {
            self.anchor = Some(ScrollAnchor {
                view,
                prompt: PromptKey::new(prompt, occurrence),
                reply,
                offset_from_row,
            });
        }
    }

    pub(super) fn restored_scroll(&mut self, turns: &Turns, pitch: f32) -> Option<f32> {
        if !std::mem::take(&mut self.restore_after_refresh) {
            return None;
        }
        let anchor = self
            .anchor
            .as_ref()
            .filter(|anchor| Some(anchor.view) == self.scope)?;
        let index = self.rows.iter().position(|&row| {
            let (prompt, occurrence, reply) = self.row_identity(turns, row);
            anchor.prompt.parts() == (prompt.started_at, prompt.title.as_deref(), occurrence)
                && anchor.reply == reply
        })?;
        Some((index as f32 * pitch + anchor.offset_from_row).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_history::SessionIndex;
    use crate::transcripts::PromptGroup;
    use crate::usage::SessionCost;
    use chrono::{TimeZone, Timelike};

    fn reply(day: NaiveDate, hour: u32, tokens: u64, tool: &str) -> Turn {
        let mut turn = Turn::default();
        turn.time = Local
            .from_local_datetime(&day.and_hms_opt(hour, 0, 0).unwrap())
            .single()
            .map(|time| time.with_timezone(&Utc));
        turn.input = tokens;
        turn.tools.push(tool.to_owned());
        turn
    }

    fn fixture(groups: Vec<(&str, Vec<Turn>)>) -> Turns {
        let mut rows = Vec::new();
        let groups = groups
            .into_iter()
            .map(|(title, replies)| {
                let start = rows.len();
                let count = replies
                    .iter()
                    .filter(|reply| reply.operation.is_none())
                    .count();
                let started_at = replies.iter().filter_map(|reply| reply.time).min();
                rows.extend(replies);
                PromptGroup {
                    title: Some(title.to_owned()),
                    replies: start..rows.len(),
                    reply_count: count,
                    started_at,
                }
            })
            .collect();
        Turns {
            canonical_session_id: None,
            total: rows.iter().map(Turn::total).sum(),
            rows,
            groups,
            complete: true,
            cut: false,
        }
    }

    fn session() -> Session {
        priced(Tool::Codex, 0.0, 0)
    }

    fn priced(tool: Tool, usd: f64, unpriced: u64) -> Session {
        Session {
            tool,
            id: "generated".into(),
            last_active_ms: None,
            tokens: Default::default(),
            models: Default::default(),
            projects: Default::default(),
            local_cost: SessionCost { usd, unpriced },
            native_total: Some(1_000),
            recorded_calls: None,
            metadata: Default::default(),
        }
    }

    /// Two prompts of 100 and 300 tokens yesterday, and 600 today.
    fn costed(reported: [Option<f64>; 4]) -> (Turns, NaiveDate) {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let yesterday = today.pred_opt().unwrap();
        let mut rows = [
            reply(yesterday, 9, 100, "Read"),
            reply(yesterday, 10, 300, "Read"),
            reply(today, 9, 600, "Edit"),
            reply(today, 10, 0, "Edit"),
        ];
        rows[3].unavailable = true;
        for (row, usd) in rows.iter_mut().zip(reported) {
            row.reported_cost = usd;
        }
        let [first, second, third, fourth] = rows;
        let turns = fixture(vec![
            ("Earlier", vec![first, second]),
            ("Later", vec![third, fourth]),
        ]);
        (turns, today)
    }

    fn prices(
        turns: &Turns,
        session: &Session,
        range: SessionRange,
        today: NaiveDate,
    ) -> Vec<(Option<f64>, u128)> {
        let mut view = PromptRows::default();
        view.prepare(
            turns,
            (session, SessionRange::AllDates),
            (range, today),
            false,
        );
        for group in &view.groups {
            let replies = group
                .replies
                .iter()
                .map(|&index| view.pricing.price(&turns.rows[index]));
            let (usd, unpriced) = replies.fold((0.0, 0), |sum, price| {
                (sum.0 + price.0.unwrap_or(0.0), sum.1 + price.1)
            });
            assert!((usd - group.price.0.unwrap_or(0.0)).abs() < 1e-12);
            assert_eq!(unpriced, group.price.1);
        }
        view.groups.iter().map(|group| group.price).collect()
    }

    #[test]
    fn replies_split_the_session_cost_by_tokens() {
        let (mut turns, today) = costed([None; 4]);
        let session = priced(Tool::Claude, 2.0, 0);
        let all = prices(&turns, &session, SessionRange::AllDates, today);
        assert_eq!(all, [(Some(1.2), 0), (Some(0.8), 0)]);
        // Without its own cost, a shorter range shows its part of the whole.
        let range = prices(&turns, &session, SessionRange::Today, today);
        assert_eq!(range, all[..1]);

        // Replies that could not be read are not charged to the others.
        turns.complete = false;
        let mut longer = priced(Tool::Codex, 2.0, 0);
        longer.native_total = Some(2_000);
        let part = prices(&turns, &longer, SessionRange::AllDates, today);
        assert_eq!(part, [(Some(0.6), 0), (Some(0.4), 0)]);
        // The scanner counts Claude's subagents with the session that started them.
        turns.complete = true;
        turns.rows[3].unavailable = false;
        let mut parent = priced(Tool::Claude, 2.0, 0);
        parent.native_total = Some(2_000);
        assert_eq!(prices(&turns, &parent, SessionRange::AllDates, today), part);
        let mut view = PromptRows::default();
        let scope = (SessionRange::AllDates, today);
        view.prepare(&turns, (&parent, SessionRange::AllDates), scope, false);
        assert_eq!(view.other, Some((1_000, (Some(1.0), 0))));
        let today_only = (SessionRange::Today, today);
        view.prepare(&turns, (&parent, SessionRange::AllDates), today_only, false);
        assert_eq!(view.other, None);
        let session = priced(Tool::Codex, 2.0, 300);
        view.prepare(&turns, (&session, SessionRange::AllDates), scope, false);
        assert_eq!(view.other, None);
        assert!(matches!(
            view.pricing,
            ReplyPricing::Share { partial: true, .. }
        ));
        // A session with nothing priced has no reply prices either.
        let unpriced = prices(
            &turns,
            &priced(Tool::Codex, 0.0, 1_000),
            SessionRange::AllDates,
            today,
        );
        assert_eq!(unpriced, [(None, 600), (None, 400)]);
        let free = priced(Tool::LmStudio, 0.0, 0);
        let free = prices(&turns, &free, SessionRange::AllDates, today);
        assert_eq!(free, [(Some(0.0), 0), (Some(0.0), 0)]);
    }

    #[test]
    fn replies_add_up_to_what_the_list_shows_for_each_range() {
        let (turns, today) = costed([None; 4]);
        // Yesterday's model costs a tenth of today's.
        let used = |tokens, usd| {
            let mut session = priced(Tool::Claude, usd, 0);
            session.native_total = Some(tokens);
            session
        };
        let mut index = SessionIndex::new(vec![used(1_000, 3.2)], Default::default());
        index.add_ranges(
            today,
            [
                (SessionRange::Today, vec![used(600, 3.0)]),
                (SessionRange::Yesterday, vec![used(400, 0.2)]),
                (SessionRange::ThisMonth, vec![used(1_000, 3.2)]),
            ],
        );
        let row = &index.rows[0];
        for (range, expected) in [
            (SessionRange::Today, vec![3.0]),
            (SessionRange::Yesterday, vec![0.2]),
            (SessionRange::ThisMonth, vec![1.92, 1.28]),
            (SessionRange::AllDates, vec![1.92, 1.28]),
        ] {
            let mut view = PromptRows::default();
            view.prepare(&turns, row.usage(range), (range, today), false);
            let prices: Vec<_> = view
                .groups
                .iter()
                .map(|group| (group.price.0.unwrap() * 1e6).round() / 1e6)
                .collect();
            assert_eq!(prices, expected);
            let shown: f64 = prices.iter().sum();
            let total = index.period(range, today).total;
            assert!((shown - total.cost_usd).abs() < 1e-6);
            assert_eq!(
                total.tokens,
                view.groups.iter().map(|group| group.tokens).sum()
            );
        }
        assert!(row.coverage(SessionRange::ThisWeek, today).is_none());
        // Past midnight the scanned day keeps its figures until the next scan.
        let day = index.today(today.succ_opt().unwrap());
        for (range, tokens) in [(SessionRange::Today, 600), (SessionRange::Yesterday, 400)] {
            assert_eq!(index.period(range, day).total.tokens, tokens);
        }
    }

    #[test]
    fn recorded_reply_costs_win_over_a_split() {
        let all = SessionRange::AllDates;
        let (turns, today) = costed([Some(0.25), None, Some(0.5), Some(90.0)]);
        for tool in [Tool::Pi, Tool::Omp, Tool::OpenCode] {
            let recorded = prices(&turns, &priced(tool, 9.0, 0), all, today);
            assert_eq!(recorded, [(Some(0.5), 0), (Some(0.25), 300)]);
        }
        let hidden = prices(&turns, &priced(Tool::Reasonix, 9.0, 0), all, today);
        assert_eq!(hidden, [(None, 0), (None, 0)]);

        // Pi falls back to the split when its provider reports no prices.
        let (turns, today) = costed([None; 4]);
        let split = prices(&turns, &priced(Tool::Pi, 1.0, 0), all, today);
        assert_eq!(split, [(Some(0.6), 0), (Some(0.4), 0)]);
        let recorded = prices(&turns, &priced(Tool::OpenCode, 1.0, 0), all, today);
        assert_eq!(recorded, [(None, 600), (None, 400)]);
    }

    #[test]
    fn session_scroll_keeps_the_reordered_expanded_reply_and_its_inset() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let scope = (SessionRange::AllDates, day);
        let mut operation = reply(day, 1, 10, "Edit");
        operation.operation = Some(Operation::ToolUsage);
        let mut turns = fixture(vec![
            ("Editing", vec![operation, reply(day, 2, 90, "Edit")]),
            ("Reading", vec![reply(day, 3, 250, "Read")]),
        ]);
        let mut view = PromptRows::default();
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, true);
        view.toggle(0, &turns);
        view.remember_scroll(&turns, 95.0, 26.0, 30.0);

        turns.rows[1].input = 300;
        view.invalidate();
        view.keep_expanded_after(Some(&turns));
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, true);
        assert_eq!(view.restored_scroll(&turns, 30.0), Some(65.0));
        assert_eq!(view.restored_scroll(&turns, 30.0), None);

        view.remember_scroll(&turns, 28.0, 26.0, 30.0);
        turns.rows[2].input = 400;
        view.keep_expanded_after(Some(&turns));
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, true);
        assert_eq!(view.restored_scroll(&turns, 30.0), Some(58.0));
    }

    #[test]
    fn session_scroll_keeps_an_operation_when_its_first_reply_arrives() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let scope = (SessionRange::AllDates, day);
        let make_turns = |has_reply| {
            let mut operation = reply(day, 1, 10, "Edit");
            operation.operation = Some(Operation::ToolUsage);
            let mut editing = vec![operation];
            if has_reply {
                editing.push(reply(day, 3, 300, "Edit"));
            }
            fixture(vec![
                ("Editing", editing),
                ("Reading", vec![reply(day, 2, 150, "Read")]),
            ])
        };
        let first = make_turns(false);
        let mut view = PromptRows::default();
        view.prepare(&first, (&session(), SessionRange::AllDates), scope, true);
        view.toggle(0, &first);
        view.remember_scroll(&first, 65.0, 26.0, 30.0);

        let refreshed = make_turns(true);
        view.keep_expanded_after(Some(&refreshed));
        view.prepare(
            &refreshed,
            (&session(), SessionRange::AllDates),
            scope,
            true,
        );
        assert!(view.is_expanded(0));
        assert_eq!(view.restored_scroll(&refreshed, 30.0), Some(35.0));
    }

    #[test]
    fn session_scroll_matches_repeated_prompts_after_source_indices_shift() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let scope = (SessionRange::AllDates, day);
        let missing_time = |tokens| {
            let mut turn = Turn::default();
            turn.input = tokens;
            turn
        };
        let turns = fixture(vec![
            ("Unused earlier prompt", vec![missing_time(1)]),
            ("Repeated prompt", vec![missing_time(80)]),
            ("Repeated prompt", vec![missing_time(160)]),
        ]);
        let mut view = PromptRows::default();
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, false);
        view.toggle(2, &turns);
        view.remember_scroll(&turns, 33.0, 26.0, 30.0);

        let mut refreshed = fixture(vec![
            ("Repeated prompt", vec![missing_time(80)]),
            ("Repeated prompt", vec![missing_time(160)]),
            ("New prompt", vec![reply(day, 4, 60, "Read")]),
        ]);
        view.keep_expanded_after(Some(&refreshed));
        view.prepare(
            &refreshed,
            (&session(), SessionRange::AllDates),
            scope,
            false,
        );
        assert!(view.is_expanded(1));
        assert!(!view.is_expanded(0));
        assert_eq!(view.restored_scroll(&refreshed, 30.0), Some(63.0));

        view.remember_scroll(&refreshed, 63.0, 26.0, 30.0);
        refreshed.groups[1].title = Some("Replacement".to_owned());
        view.keep_expanded_after(Some(&refreshed));
        view.prepare(
            &refreshed,
            (&session(), SessionRange::AllDates),
            scope,
            false,
        );
        assert_eq!(view.restored_scroll(&refreshed, 30.0), None);
    }

    #[test]
    fn session_scroll_leaves_top_manual_sort_and_date_navigation_alone() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let scope = (SessionRange::AllDates, day);
        let turns = fixture(vec![
            ("Earlier", vec![reply(day, 1, 50, "Read")]),
            ("Later", vec![reply(day, 3, 20, "Read")]),
        ]);
        let mut view = PromptRows::default();
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, false);
        view.remember_scroll(&turns, 0.0, 26.0, 30.0);
        view.keep_expanded_after(Some(&turns));
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, false);
        assert_eq!(view.restored_scroll(&turns, 30.0), None);

        view.remember_scroll(&turns, 34.0, 26.0, 30.0);
        view.prepare(&turns, (&session(), SessionRange::AllDates), scope, true);
        assert_eq!(view.restored_scroll(&turns, 30.0), None);
        view.keep_expanded_after(Some(&turns));
        view.prepare(
            &turns,
            (&session(), SessionRange::AllDates),
            (SessionRange::Today, day),
            true,
        );
        assert_eq!(view.restored_scroll(&turns, 30.0), None);
    }

    #[test]
    fn filters_replies_without_discarding_prompts_or_open_groups_on_refresh() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let yesterday = today.pred_opt().unwrap();
        let previous_month = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let rows = vec![
            reply(previous_month, 23, 40, "Bash"),
            reply(yesterday, 23, 60, "Edit"),
            reply(today, 0, 160, "Read"),
            reply(today, 1, 130, "Read"),
        ];
        let group = |start: usize, end: usize, title: &str| PromptGroup {
            title: Some(title.to_owned()),
            replies: start..end,
            reply_count: end - start,
            started_at: rows[start].time,
        };
        let groups = vec![
            group(0, 1, "First prompt"),
            group(1, 3, "Prompt from yesterday"),
            group(3, 4, "Prompt from today"),
        ];
        let mut turns = Turns {
            canonical_session_id: None,
            total: 390,
            rows,
            groups,
            complete: true,
            cut: false,
        };
        let mut view = PromptRows::default();
        for (range, expected) in [
            (SessionRange::AllDates, 390),
            (SessionRange::ThisMonth, 350),
            (SessionRange::Yesterday, 60),
            (SessionRange::Today, 290),
        ] {
            view.prepare(
                &turns,
                (&session(), SessionRange::AllDates),
                (range, today),
                false,
            );
            assert_eq!(
                view.groups.iter().map(|group| group.tokens).sum::<u128>(),
                expected
            );
        }
        let inherited = &view.groups[1];
        assert_eq!(inherited.source, 1);
        assert_eq!(
            inherited
                .first_reply_at
                .unwrap()
                .with_timezone(&Local)
                .hour(),
            0
        );
        assert_eq!(inherited.tool_count, 1);
        view.toggle(1, &turns);
        view.toggle(2, &turns);
        assert!(view.rows.iter().any(|row| matches!(
            row,
            Row::Reply {
                index: 2,
                number: 1,
                ..
            }
        )));
        assert!(view.rows.iter().any(|row| matches!(
            row,
            Row::Reply {
                index: 3,
                number: 1,
                ..
            }
        )));

        turns.rows.push(reply(today, 2, 4, "Read"));
        turns.groups[2].replies.end += 1;
        view.invalidate();
        view.keep_expanded_after(Some(&turns));
        view.prepare(
            &turns,
            (&session(), SessionRange::AllDates),
            (SessionRange::Today, today),
            true,
        );
        assert!(view.is_expanded(1) && view.is_expanded(2));
        assert!(view.rows.iter().any(|row| matches!(
            row,
            Row::Reply {
                index: 4,
                number: 2,
                ..
            }
        )));
        view.toggle(1, &turns);
        assert!(view.is_expanded(2));

        turns.rows[2].unavailable = true;
        view.invalidate();
        view.prepare(
            &turns,
            (&session(), SessionRange::AllDates),
            (SessionRange::Today, today),
            false,
        );
        let inherited = view.groups.iter().find(|group| group.source == 1).unwrap();
        assert!(!inherited.measured && inherited.unavailable);
        view.prepare(
            &turns,
            (&session(), SessionRange::AllDates),
            (SessionRange::ThisMonth, today),
            false,
        );
        let inherited = view.groups.iter().find(|group| group.source == 1).unwrap();
        assert!(inherited.measured && inherited.unavailable);
        assert_eq!(inherited.tokens, 60);
    }
}

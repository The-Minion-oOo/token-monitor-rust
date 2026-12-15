use crate::session_history::SessionRange;
use crate::transcripts::{Turn, Turns};
use chrono::{DateTime, Local, NaiveDate, Utc};
use std::collections::{BTreeMap, BTreeSet};

type Identity = (Option<DateTime<Utc>>, Option<String>);

#[derive(Clone, Copy)]
pub(super) enum Row {
    Prompt(usize),
    Reply { index: usize, number: usize },
}

pub(super) struct Group {
    pub(super) source: usize,
    pub(super) replies: Vec<usize>,
    pub(super) reply_count: usize,
    pub(super) measured: bool,
    pub(super) unavailable: bool,
    pub(super) tokens: u128,
    pub(super) first_reply_at: Option<DateTime<Utc>>,
    pub(super) tool_count: usize,
}

#[derive(Default)]
pub(crate) struct PromptRows {
    pub(in crate::windows) open_on_load: bool,
    pub(super) groups: Vec<Group>,
    pub(super) rows: Vec<Row>,
    expanded: BTreeMap<usize, Identity>,
    scope: Option<(SessionRange, NaiveDate, bool)>,
}

impl PromptRows {
    pub(in crate::windows) fn invalidate(&mut self) {
        self.scope = None;
    }

    pub(in crate::windows) fn keep_expanded_after(&mut self, latest: Option<&Turns>) {
        if let Some(latest) = latest {
            self.expanded.retain(|&index, (time, title)| {
                latest
                    .groups
                    .get(index)
                    .is_some_and(|group| group.first_reply_at == *time && group.title == *title)
            });
        }
        self.invalidate();
    }

    pub(super) fn prepare(&mut self, turns: &Turns, scope: (SessionRange, NaiveDate), order: bool) {
        let view = (scope.0, scope.1, order);
        if self.scope == Some(view) {
            return;
        }
        self.scope = Some(view);
        self.groups.clear();
        let window = scope.0.bounds(scope.1);
        for (source, group) in turns.groups.iter().enumerate() {
            let replies: Vec<_> = group
                .replies
                .clone()
                .filter(|&index| {
                    window.is_none_or(|(first, last)| {
                        turns.rows[index].time.is_some_and(|time| {
                            (first..=last).contains(&time.with_timezone(&Local).date_naive())
                        })
                    })
                })
                .collect();
            if replies.is_empty() {
                continue;
            }
            let records = || replies.iter().map(|&index| &turns.rows[index]);
            let assistant = || records().filter(|row| row.operation.is_none());
            let measured = || records().filter(|row| !row.unavailable);
            self.groups.push(Group {
                source,
                reply_count: assistant().count(),
                measured: measured().next().is_some(),
                unavailable: records().any(|row| row.unavailable),
                tokens: measured().map(Turn::total).sum(),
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
                    self.rows.push(Row::Reply { index, number });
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
        let group = &turns.groups[source];
        self.expanded
            .insert(source, (group.first_reply_at, group.title.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::PromptGroup;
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
            first_reply_at: rows[start].time,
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
        };
        let mut view = PromptRows::default();
        for (range, expected) in [
            (SessionRange::AllDates, 390),
            (SessionRange::ThisMonth, 350),
            (SessionRange::Yesterday, 60),
            (SessionRange::Today, 290),
        ] {
            view.prepare(&turns, (range, today), false);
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
                number: 1
            }
        )));
        assert!(view.rows.iter().any(|row| matches!(
            row,
            Row::Reply {
                index: 3,
                number: 1
            }
        )));

        turns.rows.push(reply(today, 2, 4, "Read"));
        turns.groups[2].replies.end += 1;
        view.invalidate();
        view.keep_expanded_after(Some(&turns));
        view.prepare(&turns, (SessionRange::Today, today), true);
        assert!(view.is_expanded(1) && view.is_expanded(2));
        assert!(view.rows.iter().any(|row| matches!(
            row,
            Row::Reply {
                index: 4,
                number: 2
            }
        )));
        view.toggle(1, &turns);
        assert!(view.is_expanded(2));

        turns.rows[2].unavailable = true;
        view.invalidate();
        view.prepare(&turns, (SessionRange::Today, today), false);
        let inherited = view.groups.iter().find(|group| group.source == 1).unwrap();
        assert!(!inherited.measured && inherited.unavailable);
        view.prepare(&turns, (SessionRange::ThisMonth, today), false);
        let inherited = view.groups.iter().find(|group| group.source == 1).unwrap();
        assert!(inherited.measured && inherited.unavailable);
        assert_eq!(inherited.tokens, 60);
    }
}

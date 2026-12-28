//! Presentation for Antigravity's named model quotas.

use crate::windows::limit_readings::{Kind, Window, antigravity_group};

const PERIODS: [Kind; 2] = [Kind::Session, Kind::Weekly];

pub(super) struct Group<'a> {
    pub(super) name: &'a str,
    pub(super) windows: Vec<&'a Window>,
}

pub(super) fn period(window: &Window) -> &'static str {
    match window.kind {
        Kind::Session => "5-hour",
        Kind::Weekly => "Weekly",
        _ => "",
    }
}

fn groups<'a>(windows: impl IntoIterator<Item = &'a Window>) -> Option<Vec<Group<'a>>> {
    let mut groups: Vec<Group<'a>> = Vec::new();
    for window in windows {
        let name = antigravity_group(&window.label, window.kind)?;
        if let Some(group) = groups.iter_mut().find(|group| group.name == name) {
            group.windows.push(window);
        } else {
            groups.push(Group {
                name,
                windows: vec![window],
            });
        }
    }
    (!groups.is_empty()).then_some(groups)
}

pub(super) fn headings(windows: &[Window]) -> Option<Vec<Group<'_>>> {
    let mut groups = groups(
        windows
            .iter()
            .filter(|window| PERIODS.contains(&window.kind)),
    )?;
    groups.sort_by_key(|group| match group.name {
        "Gemini" => 0,
        "Claude/GPT" => 1,
        "Gemini 4 Argon" => 2,
        _ => 3,
    });
    for group in &mut groups {
        group.windows.sort_by_key(|window| window.kind);
    }
    Some(groups)
}

pub(super) fn legacy_weekly(windows: &[Window]) -> impl Iterator<Item = &Window> {
    windows.iter().filter(|window| {
        window.kind == Kind::Weekly
            && (window.used.is_some() || antigravity_group(&window.label, window.kind).is_some())
    })
}

pub(super) fn visible(window: &Window) -> bool {
    window.used.is_some() || antigravity_group(&window.label, window.kind).is_some()
}

fn remaining(window: &Window) -> f64 {
    // The weekly reading is the measurement when a five-hour lane is blocked.
    window
        .left()
        .filter(|_| window.antigravity_lane.is_none())
        .unwrap_or(f64::INFINITY)
}

fn tightest<'a>(group: &Group<'a>, kind: Kind) -> Option<&'a Window> {
    group
        .windows
        .iter()
        .copied()
        .filter(|window| window.kind == kind)
        .min_by(|a, b| remaining(a).total_cmp(&remaining(b)))
}

pub(super) fn compact(windows: &[Window]) -> Option<Vec<(&Window, Option<&str>)>> {
    let groups = groups(windows.iter())?;
    if let [group] = groups.as_slice() {
        return Some(
            PERIODS
                .into_iter()
                .filter_map(|kind| tightest(group, kind))
                .filter(|window| window.used.is_some())
                .map(|window| (window, None))
                .collect(),
        );
    }

    let mut picks: Vec<_> = groups
        .iter()
        .enumerate()
        .filter_map(|(index, group)| {
            let session = tightest(group, Kind::Session);
            let weekly = tightest(group, Kind::Weekly);
            let window = match (session, weekly) {
                (Some(session), Some(weekly))
                    if remaining(weekly) < remaining(session)
                        && (remaining(weekly) < 20.0 || !remaining(session).is_finite()) =>
                {
                    weekly
                }
                (session, weekly) => session.or(weekly)?,
            };
            Some((index, window, group.name))
        })
        .collect();
    picks.sort_by(|a, b| remaining(a.1).total_cmp(&remaining(b.1)));
    picks.truncate(2);
    picks.retain(|(_, window, _)| window.used.is_some());
    picks.sort_by_key(|pick| pick.0);
    let several = picks.len() > 1;
    Some(
        picks
            .into_iter()
            .map(|(_, window, name)| (window, several.then_some(name)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::limit_readings::AntigravityLane;

    fn window(label: &str, kind: Kind, left: Option<f64>) -> Window {
        let mut window = Window::named(
            label.into(),
            None,
            left.map(|left| 100.0 - left),
            None,
            None,
        );
        window.kind = kind;
        if left.is_none() {
            window.antigravity_lane = Some(AntigravityLane::Unavailable);
        }
        window
    }

    #[test]
    fn antigravity_limits_group_only_labeled_periods_and_keep_unavailable_lanes() {
        let windows = [
            window("Gemini 4 Argon Weekly", Kind::Weekly, Some(9.0)),
            window("Claude/GPT · Weekly", Kind::Weekly, Some(50.0)),
            window("Gemini 5-hour", Kind::Session, None),
            window("Gemini · Weekly", Kind::Weekly, Some(80.0)),
            window("Gemini 4 Argon 5h", Kind::Session, Some(45.0)),
        ];
        let groups = headings(&windows).unwrap();
        let names: Vec<_> = groups.iter().map(|group| group.name).collect();
        assert_eq!(names, ["Gemini", "Claude/GPT", "Gemini 4 Argon"]);
        assert_eq!(groups[0].windows, [&windows[2], &windows[3]]);
        assert_eq!(groups[2].windows, [&windows[4], &windows[0]]);
        assert_eq!(groups[0].windows[0].used, None);

        let mut legacy = windows.to_vec();
        legacy.push(window("Legacy model", Kind::Weekly, Some(27.0)));
        assert!(headings(&legacy).is_none());
        assert!(compact(&legacy).is_none());
        let weekly: Vec<_> = legacy_weekly(&legacy)
            .map(|window| window.label.as_str())
            .collect();
        assert_eq!(
            weekly,
            [
                "Gemini 4 Argon Weekly",
                "Claude/GPT · Weekly",
                "Gemini · Weekly",
                "Legacy model"
            ]
        );
    }

    #[test]
    fn antigravity_compact_does_not_round_the_cutoff_or_reorder_the_selected_groups() {
        let picks = |weekly| {
            let windows = [
                window("Gemini 5-hour", Kind::Session, Some(35.0)),
                window("Gemini Weekly", Kind::Weekly, Some(weekly)),
                window("Claude/GPT 5h", Kind::Session, Some(85.0)),
                window("Gemini 4 Argon 5-hour", Kind::Session, Some(11.0)),
                window("Gemini 4 Argon Weekly", Kind::Weekly, None),
            ];
            compact(&windows)
                .unwrap()
                .into_iter()
                .map(|(window, group)| (window.kind, group.unwrap().to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            picks(20.0),
            [
                (Kind::Session, "Gemini".into()),
                (Kind::Session, "Gemini 4 Argon".into())
            ]
        );
        assert_eq!(
            picks(19.99),
            [
                (Kind::Weekly, "Gemini".into()),
                (Kind::Session, "Gemini 4 Argon".into())
            ]
        );
    }

    #[test]
    fn antigravity_compact_picks_the_measured_weekly_before_a_blocked_session() {
        let mut blocked = window("Gemini 5-hour", Kind::Session, Some(0.0));
        blocked.antigravity_lane = Some(AntigravityLane::BlockedByWeekly);
        let windows = [
            blocked,
            window("Gemini Weekly", Kind::Weekly, Some(0.0)),
            window("Claude/GPT 5h", Kind::Session, Some(12.0)),
        ];
        assert_eq!(
            compact(&windows).unwrap(),
            [
                (&windows[1], Some("Gemini")),
                (&windows[2], Some("Claude/GPT"))
            ]
        );
        assert_eq!(
            compact(&windows[..2]).unwrap(),
            [(&windows[0], None), (&windows[1], None)]
        );
        let weekly_hidden = [windows[0].clone(), windows[2].clone()];
        assert_eq!(
            compact(&weekly_hidden).unwrap(),
            [
                (&weekly_hidden[0], Some("Gemini")),
                (&weekly_hidden[1], Some("Claude/GPT"))
            ]
        );
    }

    #[test]
    fn antigravity_compact_counts_an_unreported_group_before_discarding_its_row() {
        let mut unreported = window("Claude/GPT 5-hour", Kind::Session, None);
        unreported.antigravity_lane = Some(AntigravityLane::Unreported);
        let windows = [
            window("Gemini · 5h", Kind::Session, Some(50.0)),
            window("Gemini · Weekly", Kind::Weekly, Some(35.0)),
            unreported,
        ];
        assert_eq!(compact(&windows).unwrap(), [(&windows[0], None)]);
        let groups = headings(&windows).unwrap();
        assert_eq!(groups[1].windows, [&windows[2]]);
        assert!(!windows[2].shows_meter());
    }
}

use super::{
    MAX_DAILY_PAGES, MAX_PAGES, PAGE_BYTES, REQUEST_BYTES,
    schema::{Index, Key, Kind, Range, RangeEntry, Row, day_keys},
};
use crate::history::SessionDay;
use crate::usage::{Tool, empty_tool_counts};
use axum::body::Bytes;
use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SAFE_COUNT: u64 = (1 << 53) - 1;
// The pinned Javis Hub expands sparse session rows to its normalized shape.
const NORMALIZED_ROW_RESERVE: usize = 1024;

#[derive(PartialEq, Eq)]
pub(crate) struct RangeUpload {
    pub revision: String,
    pub bodies: Vec<Bytes>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct SessionUploads {
    pub named: Option<RangeUpload>,
    pub daily: Option<RangeUpload>,
    pub omitted: [usize; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BuildError {
    Unavailable,
    TooLarge,
}

impl SessionUploads {
    pub(crate) fn prepare(
        device: &str,
        observed_at: &str,
        today: &SessionDay,
        prior: &[SessionDay],
    ) -> Result<Self, BuildError> {
        let date = today.totals.day;
        let mut days = BTreeMap::new();
        for day in prior.iter().chain([today]) {
            if day.totals.day > date || days.insert(day.totals.day, day).is_some() {
                return Err(BuildError::Unavailable);
            }
        }
        let named_windows = Range::ALL
            .into_iter()
            .map(|range| {
                let (start, end) = range.window(date)?;
                Some((Key::Named(range), start, end))
            })
            .collect::<Option<Vec<_>>>();
        let named = named_windows
            .ok_or(BuildError::Unavailable)
            .and_then(|windows| {
                RangeUpload::encode_windows(
                    device,
                    observed_at,
                    &days,
                    windows.into_iter(),
                    MAX_PAGES,
                )
            });
        let daily =
            if day_keys(date).count() == 31 && day_keys(date).all(|day| days.contains_key(&day)) {
                RangeUpload::encode_windows(
                    device,
                    observed_at,
                    &days,
                    day_keys(date).map(|day| (Key::Date(day), day, day)),
                    MAX_DAILY_PAGES,
                )
            } else {
                Err(BuildError::Unavailable)
            };
        if let (Err(named), Err(daily)) = (&named, &daily) {
            return Err(
                if *named == BuildError::TooLarge || *daily == BuildError::TooLarge {
                    BuildError::TooLarge
                } else {
                    BuildError::Unavailable
                },
            );
        }
        let omitted = if daily.is_ok() {
            let month = date.with_day(1).ok_or(BuildError::Unavailable)?;
            [
                today.sessions.len(),
                days.range(month..=date)
                    .flat_map(|(_, day)| &day.sessions)
                    .map(|session| (session.tool, session.identity))
                    .collect::<BTreeSet<_>>()
                    .len(),
            ]
        } else {
            [0, 0]
        };
        Ok(Self {
            named: named.ok(),
            daily: daily.ok(),
            omitted,
        })
    }
}

impl RangeUpload {
    fn encode_windows(
        device: &str,
        observed_at: &str,
        all_days: &BTreeMap<NaiveDate, &SessionDay>,
        windows: impl Iterator<Item = (Key, NaiveDate, NaiveDate)>,
        page_limit: usize,
    ) -> Result<Self, BuildError> {
        let mut index = Index::new();
        let mut pages = Vec::new();
        for (key, start, end) in windows {
            let days = all_days.range(start..=end).map(|(_, day)| *day);
            let first_page = pages.len();
            let expected_days = (end - start).num_days() + 1;
            if days.clone().count() as i64 != expected_days {
                return Err(BuildError::Unavailable);
            }
            let (totals, rows) = encode(key, device, days)?;
            let count = rows.len();
            pack(rows, &mut pages, page_limit)?;
            index.insert(
                key,
                RangeEntry {
                    start: start.to_string(),
                    end: end.to_string(),
                    totals,
                    sessions: count,
                    projects: 0,
                    first_page,
                    page_count: pages.len() - first_page,
                },
            );
        }

        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/fixed-range-sender\0");
        digest.update(device.as_bytes());
        digest.update(b"\0");
        digest.update(observed_at.as_bytes());
        let index_bytes = serde_json::to_vec(&index).map_err(|_| BuildError::Unavailable)?;
        digest.update(&index_bytes);
        for rows in &pages {
            digest.update(serde_json::to_vec(rows).map_err(|_| BuildError::Unavailable)?);
        }
        let revision = format!("{:x}", digest.finalize());
        let page_count = pages.len();
        if page_count == 0 {
            pages.push(Vec::new());
        }
        let mut bodies = Vec::with_capacity(pages.len());
        for (page, rows) in pages.into_iter().enumerate() {
            let mut body =
                json!({"revision":revision, "observedAt":observed_at, "page":page, "rows":rows});
            if page == 0 {
                body["ranges"] =
                    serde_json::to_value(&index).map_err(|_| BuildError::Unavailable)?;
                body["totalPages"] = page_count.into();
            }
            let bytes = serde_json::to_vec(&body).map_err(|_| BuildError::Unavailable)?;
            if bytes.len() > REQUEST_BYTES {
                return Err(BuildError::TooLarge);
            }
            bodies.push(bytes.into());
        }
        Ok(Self { revision, bodies })
    }
}

fn encode<'a>(
    key: Key,
    device: &str,
    days: impl Iterator<Item = &'a SessionDay>,
) -> Result<(Value, Vec<Row>), BuildError> {
    let mut clients = empty_tool_counts::<u64>();
    let mut sessions = BTreeMap::new();
    for day in days {
        for (total, count) in clients.iter_mut().zip(day.totals.tokens) {
            add(total, count)?;
        }
        for session in &day.sessions {
            add(
                sessions
                    .entry((session.tool, session.identity))
                    .or_default(),
                session.tokens,
            )?;
        }
    }

    let mut total = 0;
    let mut accounted = empty_tool_counts::<u64>();
    let mut client_counts = serde_json::Map::new();
    for (tool, count) in Tool::ALL.into_iter().zip(clients) {
        add(&mut total, count)?;
        if count != 0 {
            client_counts.insert(tool.id().to_owned(), count.into());
        }
    }
    let mut rows = Vec::with_capacity(sessions.len());
    for ((tool, source_id), tokens) in sessions {
        let count = &mut accounted[tool.index()];
        add(count, tokens)?;
        if *count > clients[tool.index()] {
            return Err(BuildError::Unavailable);
        }
        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/shared-session\0");
        digest.update(device.as_bytes());
        digest.update(b"\0");
        digest.update(tool.id().as_bytes());
        digest.update(b"\0");
        digest.update(source_id);
        let id = format!("{:x}", digest.finalize());
        rows.push(Row(
            key,
            Kind::Sessions,
            format!("{}:{id}", tool.id()),
            json!({"client":tool.id(),"sessionId":id,"totalTokens":tokens,"unpricedTokens":tokens}),
        ));
    }
    let totals = json!({
        "totalTokens":total,"unpricedTokens":total,
        "clients":client_counts,"clientUnpricedTokens":client_counts,
    });
    Ok((totals, rows))
}

fn add(total: &mut u64, value: u64) -> Result<(), BuildError> {
    *total = total
        .checked_add(value)
        .filter(|&sum| sum <= MAX_SAFE_COUNT)
        .ok_or(BuildError::TooLarge)?;
    Ok(())
}

fn pack(rows: Vec<Row>, pages: &mut Vec<Vec<Row>>, page_limit: usize) -> Result<(), BuildError> {
    let mut page = Vec::new();
    let mut bytes = 2;
    for row in rows {
        let size = serde_json::to_vec(&row)
            .map_err(|_| BuildError::Unavailable)?
            .len()
            + NORMALIZED_ROW_RESERVE;
        if size + 2 > PAGE_BYTES {
            return Err(BuildError::TooLarge);
        }
        if bytes + usize::from(!page.is_empty()) + size > PAGE_BYTES {
            push_page(pages, std::mem::take(&mut page), page_limit)?;
            bytes = 2;
        }
        bytes += usize::from(!page.is_empty()) + size;
        page.push(row);
    }
    if !page.is_empty() {
        push_page(pages, page, page_limit)?;
    }
    Ok(())
}

fn push_page(
    pages: &mut Vec<Vec<Row>>,
    page: Vec<Row>,
    page_limit: usize,
) -> Result<(), BuildError> {
    if pages.len() >= page_limit {
        return Err(BuildError::TooLarge);
    }
    pages.push(page);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{DailyTotal, SessionCount};
    use chrono::{Days, NaiveDate};

    fn day(date: NaiveDate, tokens: u64) -> SessionDay {
        let mut totals = empty_tool_counts();
        totals[Tool::Claude.index()] = tokens;
        SessionDay {
            totals: DailyTotal {
                day: date,
                tokens: totals,
            },
            sessions: (tokens > 0)
                .then_some(SessionCount {
                    tool: Tool::Claude,
                    identity: [7; 32],
                    tokens,
                })
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn same_session_has_only_the_tokens_for_each_complete_date_window() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let today = day(date, 3);
        let prior = (1..=29)
            .rev()
            .map(|i| {
                day(
                    date.checked_sub_days(Days::new(i)).unwrap(),
                    if i == 1 { 7 } else { 0 },
                )
            })
            .collect::<Vec<_>>();
        let stamp = "2026-12-14T18:00:00.000Z";
        let legacy = SessionUploads::prepare("generated", stamp, &today, &prior).unwrap();
        assert!(legacy.daily.is_none());
        let first = legacy.named.unwrap();
        let repeat = SessionUploads::prepare("generated", stamp, &today, &prior)
            .unwrap()
            .named
            .unwrap();
        assert_eq!(first.revision, repeat.revision);
        assert!(first.bodies == repeat.bodies);
        let pages = first
            .bodies
            .iter()
            .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(pages[0]["ranges"]["week"]["totals"]["totalTokens"], 3);
        assert_eq!(pages[0]["ranges"]["yesterday"]["totals"]["totalTokens"], 7);
        assert_eq!(pages[0]["ranges"]["last30"]["totals"]["totalTokens"], 10);
        assert_eq!(pages[0]["rows"][0][2], pages[1]["rows"][0][2]);
        assert_eq!(pages[3]["rows"][0][3]["totalTokens"], 10);
        assert!(
            pages
                .iter()
                .all(|page| page["rows"][0][3]["title"].is_null())
        );
        assert!(matches!(
            SessionUploads::prepare("generated", stamp, &today, &prior[1..]),
            Err(BuildError::Unavailable)
        ));
    }
}

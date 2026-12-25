use super::{Client, Endpoint, get_json};
use crate::hub::project_pages::{Row, revision, valid_revision};
use crate::hub::projects::{ProjectReport, active_period};
use chrono::Utc;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

const MAX_REPORT: usize = 32 * 1024 * 1024;
const MAX_PAGE: usize = 600 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProjectRange {
    Today,
    Month,
    #[default]
    AllTime,
}

impl ProjectRange {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Month => "This month",
            Self::AllTime => "All Time",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Month => "month",
            Self::AllTime => "allTime",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectIndex {
    revision: String,
    page_count: usize,
}

#[derive(Deserialize)]
struct ProjectPage {
    rows: Vec<Row>,
}

async fn load_pages(
    client: &Client,
    endpoint: &Endpoint,
    id: &str,
    expected: &str,
) -> Option<Vec<Row>> {
    if !valid_revision(expected) {
        return None;
    }
    let mut url = endpoint.resource(&["all-time-projects"]);
    url.query_pairs_mut().append_pair("deviceId", id);
    let index: ProjectIndex = get_json(client, endpoint, url.clone(), MAX_PAGE)
        .await
        .ok()?;
    if index.revision != expected || !(1..=32).contains(&index.page_count) {
        return None;
    }
    url.query_pairs_mut().append_pair("revision", expected);
    let mut rows = Vec::new();
    for index in 0..index.page_count {
        let mut page_url = url.clone();
        page_url
            .query_pairs_mut()
            .append_pair("page", &index.to_string());
        let page: ProjectPage = get_json(client, endpoint, page_url, MAX_PAGE).await.ok()?;
        if page.rows.is_empty() {
            return None;
        }
        rows.extend(page.rows);
    }
    if !rows
        .windows(2)
        .all(|pair| pair[0].0.encode_utf16().lt(pair[1].0.encode_utf16()))
        || revision(&rows) != expected
    {
        return None;
    }
    Some(rows)
}

/// What a device reports about its projects in a period. `known` tells whether the Hub still
/// has these projects of all time.
pub(super) async fn of_device(
    client: &Client,
    endpoint: &Endpoint,
    (id, device): (&str, &Value),
    (key, period): (&str, &Value),
    known: impl FnOnce(&str) -> bool,
) -> ProjectReport {
    let mut report = ProjectReport::default();
    let Some(total) = period["totalTokens"]
        .as_u64()
        .or_else(|| period["total_tokens"].as_u64())
    else {
        return report;
    };
    if device["projectsEnabled"] == false {
        report.incomplete = total > 0;
        return report;
    }
    if key == ProjectRange::AllTime.key() {
        let overlap = device["allTimeProjectsIncomplete"] == true;
        let paged = device["allTimeProjectsOmitted"] == true;
        report.incomplete = overlap;
        if paged
            && !overlap
            && let Some(revision) = device["allTimeProjectsRevision"].as_str()
            && known(revision)
            && let Some(rows) = load_pages(client, endpoint, id, revision).await
        {
            report.add_rows(rows.iter().map(|(key, row)| (key.as_str(), row)));
            return report;
        }
        report.incomplete |= paged;
    }
    let omitted = device["periodProjectsOmitted"][key].as_u64().unwrap_or(0) > 0;
    report.add_period(period);
    report.incomplete |= omitted
        || (total > 0 && !period["projects"].is_object() && !period["sessions"].is_object());
    report
}

pub(super) async fn load(
    client: &Client,
    endpoint: &Endpoint,
    range: ProjectRange,
) -> Result<ProjectReport, &'static str> {
    let stats: Value =
        get_json(client, endpoint, endpoint.resource(&["stats"]), MAX_REPORT).await?;
    let payload: Value = get_json(
        client,
        endpoint,
        endpoint.resource(&["devices"]),
        MAX_REPORT,
    )
    .await?;
    let devices = payload["devices"]
        .as_array()
        .ok_or("The Hub did not provide its device reports.")?;
    let mut combined = ProjectReport::default();
    let mut seen = BTreeSet::new();
    let key = range.key();
    let now = Utc::now();
    for device in devices {
        let Some(id) = device["deviceId"].as_str().filter(|id| !id.is_empty()) else {
            combined.incomplete = true;
            continue;
        };
        if !seen.insert(id) {
            combined.incomplete = true;
            continue;
        }
        let Some(period) = active_period(device, key, now) else {
            continue;
        };
        let known = |revision: &str| stats["allTimeProjectRevisions"][id] == revision;
        let source = (id, device);
        let report = of_device(client, endpoint, source, (key, period), known).await;
        combined.incomplete |= report.incomplete;
        for row in report.rows.into_values() {
            combined.add(row);
        }
    }
    Ok(combined)
}

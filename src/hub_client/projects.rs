use super::{Client, Endpoint, get_json};
use crate::hub::project_pages::{Row, revision, valid_revision};
use crate::hub::projects::ProjectReport;
use serde::Deserialize;
use serde_json::Value;

const MAX_PAGE: usize = 600 * 1024;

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

/// What a device reports about its projects in a period.
pub(super) async fn of_device(
    client: &Client,
    endpoint: &Endpoint,
    (id, device): (&str, &Value),
    (key, period): (&str, &Value),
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
    if key == "allTime" {
        let overlap = device["allTimeProjectsIncomplete"] == true;
        let paged = device["allTimeProjectsOmitted"] == true;
        report.incomplete = overlap;
        if paged
            && !overlap
            && let Some(revision) = device["allTimeProjectsRevision"].as_str()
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

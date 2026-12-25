use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

const COPILOT: &[&str] = &["pjmpxvq2cmr2", "cnnb39dkkk82"];
const CURSOR: &[&str] = &[
    "rflc60xp5jp2",
    "vsny1qv7v86c",
    "cursor-ios",
    "jh0714rgjgt4",
    "mwv1g9sc7kdh",
    "k0trcq273dr6",
    "2x2chyqwmkzl",
    "enterprise-dashboard",
];

#[derive(Clone, Copy)]
enum Format {
    Statuspage(&'static [&'static str]),
    OpenCode,
    Instatus,
    Atom,
}

pub(super) struct Provider {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) page: &'static str,
    pub(super) endpoint: &'static str,
    format: Format,
}

impl Provider {
    const fn new(
        id: &'static str,
        label: &'static str,
        page: &'static str,
        endpoint: &'static str,
        format: Format,
    ) -> Self {
        Self {
            id,
            label,
            page,
            endpoint,
            format,
        }
    }

    pub(super) fn read(&self, body: &[u8]) -> Option<Reading> {
        Some(match self.format {
            Format::Statuspage(scope) => statuspage(&serde_json::from_slice(body).ok()?, scope)?,
            Format::OpenCode => opencode(&serde_json::from_slice(body).ok()?)?,
            Format::Instatus => instatus(&serde_json::from_slice(body).ok()?)?,
            Format::Atom => atom(std::str::from_utf8(body).ok()?)?,
        })
    }

    pub(super) fn content_type(&self) -> &'static str {
        match self.format {
            Format::Atom => "application/atom+xml",
            _ => "application/json",
        }
    }
}

const STATUSPAGE: Format = Format::Statuspage(&[]);
pub(super) static PROVIDERS: [Provider; 12] = [
    Provider::new(
        "claude",
        "Claude",
        "https://status.claude.com",
        "https://status.claude.com/api/v2/summary.json",
        STATUSPAGE,
    ),
    Provider::new(
        "openai",
        "OpenAI",
        "https://status.openai.com",
        "https://status.openai.com/api/v2/summary.json",
        STATUSPAGE,
    ),
    Provider::new(
        "opencode",
        "OpenCode",
        "https://status.opencode.ai",
        "https://status.opencode.ai/api/status",
        Format::OpenCode,
    ),
    Provider::new(
        "cursor",
        "Cursor",
        "https://status.x.ai",
        "https://status.x.ai/api/compat/summary.json",
        Format::Statuspage(CURSOR),
    ),
    Provider::new(
        "factory",
        "Factory Droid",
        "https://status.factory.ai",
        "https://status.factory.ai/api/v2/summary.json",
        STATUSPAGE,
    ),
    Provider::new(
        "kimi",
        "Kimi",
        "https://status.moonshot.cn",
        "https://status.moonshot.cn/api/v2/summary.json",
        STATUSPAGE,
    ),
    Provider::new(
        "github",
        "Copilot",
        "https://www.githubstatus.com",
        "https://www.githubstatus.com/api/v2/summary.json",
        Format::Statuspage(COPILOT),
    ),
    Provider::new(
        "zed",
        "Zed",
        "https://status.zed.dev",
        "https://status.zed.dev/v3/summary.json",
        Format::Instatus,
    ),
    Provider::new(
        "deepseek",
        "DeepSeek",
        "https://status.deepseek.com",
        "https://status.deepseek.com/feed.atom",
        Format::Atom,
    ),
    Provider::new(
        "devin",
        "Devin",
        "https://www.devinstatus.com",
        "https://www.devinstatus.com/api/v2/summary.json",
        STATUSPAGE,
    ),
    Provider::new(
        "minimax",
        "MiniMax (China)",
        "https://status.minimaxi.com",
        "https://status.minimaxi.com/api/v2/summary.json",
        STATUSPAGE,
    ),
    Provider::new(
        "minimax-intl",
        "MiniMax (International)",
        "https://status.minimax.io",
        "https://status.minimax.io/feed.atom",
        Format::Atom,
    ),
];

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Health {
    #[default]
    Operational,
    Degraded,
    Outage,
}

impl Health {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Operational => "Operational",
            Self::Degraded => "Degraded",
            Self::Outage => "Outage",
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Reading {
    pub(super) health: Health,
    pub(super) incident: Option<String>,
    /// What the page says about itself, for a problem without an incident.
    pub(super) summary: Option<String>,
    pub(super) incidents: usize,
    pub(super) scheduled_maintenance: usize,
    pub(super) maintenance_active: bool,
    pub(super) components: Vec<String>,
    pub(super) updated: Option<DateTime<Utc>>,
}

impl Reading {
    pub(super) fn summary(&self) -> &str {
        self.summary.as_deref().unwrap_or(match self.health {
            Health::Operational => "All systems operational",
            Health::Degraded => "Degraded Performance",
            Health::Outage => "Partial Service Outage",
        })
    }

    fn affect(&mut self, health: Health, component: &str) {
        self.health = self.health.max(health);
        if health != Health::Operational && self.components.len() < 12 {
            let component = display_text(component);
            if !component.is_empty() && !self.components.contains(&component) {
                self.components.push(component);
            }
        }
    }
}

fn display_text(value: &str) -> String {
    value.trim().chars().filter(|ch| {
        !ch.is_control()
            && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }).take(180).collect()
}

fn timestamp(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.to_utc())
}

fn text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn items<'a>(value: &'a Value, key: &str) -> Option<&'a [Value]> {
    value
        .get(key)
        .map_or(Some(&[]), |items| items.as_array().map(Vec::as_slice))
}

fn indicator(value: &str) -> Option<Health> {
    Some(match value {
        "none" | "maintenance" => Health::Operational,
        "minor" => Health::Degraded,
        "major" | "critical" => Health::Outage,
        _ => return None,
    })
}

fn component_health(value: &str) -> Option<Health> {
    Some(match value {
        "operational" | "under_maintenance" => Health::Operational,
        "degraded_performance" => Health::Degraded,
        "partial_outage" | "major_outage" => Health::Outage,
        _ => return None,
    })
}

fn in_scope(event: &Value, scope: &[&str]) -> Option<bool> {
    if scope.is_empty() {
        return Some(true);
    }
    // With no affected components there is no reliable attribution to either product.
    let components = event.get("components")?.as_array()?;
    if components.is_empty() {
        return None;
    }
    let mut matches = false;
    for row in components {
        matches |= scope.contains(&text(&row["id"])?);
    }
    Some(matches)
}

fn statuspage(value: &Value, scope: &[&str]) -> Option<Reading> {
    let mut result = Reading {
        health: if scope.is_empty() {
            indicator(text(&value["status"]["indicator"])?)?
        } else {
            Health::Operational
        },
        // The words about a whole page don't fit a part of it.
        summary: text(&value["status"]["description"])
            .filter(|_| scope.is_empty())
            .map(display_text),
        updated: text(&value["page"]["updated_at"]).and_then(timestamp),
        maintenance_active: scope.is_empty()
            && text(&value["status"]["indicator"]) == Some("maintenance"),
        ..Reading::default()
    };
    let mut returned = BTreeSet::new();
    for component in items(value, "components")? {
        if !scope.is_empty() {
            let id = text(&component["id"])?;
            if !scope.contains(&id) {
                continue;
            }
            if !returned.insert(id) {
                return None;
            }
        }
        let state = text(&component["status"])?;
        result.maintenance_active |= state == "under_maintenance";
        result.affect(component_health(state)?, text(&component["name"])?);
    }
    if returned.len() != scope.len() {
        return None;
    }
    let mut headline_rank = Health::Operational;
    for incident in items(value, "incidents")? {
        let phase = text(&incident["status"])?;
        if matches!(phase, "resolved" | "completed" | "postmortem") || !in_scope(incident, scope)? {
            continue;
        }
        let impact = text(&incident["impact"])
            .and_then(indicator)
            .unwrap_or(Health::Degraded);
        result.health = result.health.max(impact);
        result.incidents += 1;
        if (result.incident.is_none() || impact > headline_rank)
            && let Some(title) = text(&incident["name"])
        {
            headline_rank = impact;
            result.incident = Some(display_text(title));
        }
    }
    for maintenance in items(value, "scheduled_maintenances")? {
        let phase = text(&maintenance["status"])?;
        if !matches!(phase, "completed" | "canceled" | "cancelled") && in_scope(maintenance, scope)?
        {
            if phase == "scheduled" {
                result.scheduled_maintenance += 1;
            } else {
                result.maintenance_active = true;
            }
        }
    }
    Some(result)
}

fn opencode(value: &Value) -> Option<Reading> {
    let convert = |state| match state {
        "operational" => Health::Operational,
        "partial_outage" | "major_outage" | "full_outage" | "outage" => Health::Outage,
        _ => Health::Degraded,
    };
    if value["stale"].as_bool() == Some(true) {
        return None;
    }
    let state = text(&value["status"])?;
    let mut result = Reading {
        health: convert(state),
        maintenance_active: matches!(state, "maintenance" | "under_maintenance"),
        updated: value["updatedAt"]
            .as_i64()
            .and_then(DateTime::from_timestamp_millis),
        ..Reading::default()
    };
    for component in items(value, "components")? {
        let state = text(&component["status"])?;
        result.maintenance_active |= matches!(state, "maintenance" | "under_maintenance");
        result.affect(convert(state), text(&component["service"])?);
    }
    Some(result)
}

fn instatus(value: &Value) -> Option<Reading> {
    let page = text(&value["page"]["status"])?.to_ascii_lowercase();
    let group = ["all", "some", "one"]
        .iter()
        .find_map(|prefix| page.strip_prefix(prefix))
        .unwrap_or(&page);
    let health = match group {
        "up" | "undermaintenance" => Health::Operational,
        "hasissues" | "degradedperformance" | "minoroutage" => Health::Degraded,
        "partialoutage" | "majoroutage" => Health::Outage,
        _ => return None,
    };
    let mut result = Reading {
        health,
        maintenance_active: group == "undermaintenance",
        ..Reading::default()
    };
    for maintenance in items(value, "activeMaintenances")? {
        let phase = text(&maintenance["status"]).map(str::to_ascii_lowercase);
        if matches!(
            phase.as_deref(),
            Some("scheduled" | "notstartedyet" | "upcoming")
        ) {
            result.scheduled_maintenance += 1;
        } else {
            result.maintenance_active = true;
        }
    }
    let mut highest_incident = Health::Operational;
    for event in items(value, "activeIncidents")? {
        let impact = match text(&event["impact"])?.to_ascii_lowercase().as_str() {
            "majoroutage" | "partialoutage" => Health::Outage,
            _ => Health::Degraded,
        };
        let title = text(&event["name"])?;
        result.incidents += 1;
        result.health = result.health.max(impact);
        if impact > highest_incident {
            highest_incident = impact;
            result.incident = Some(display_text(title));
            result.updated = text(&event["updatedAt"]).and_then(timestamp);
        }
    }
    Some(result)
}

#[derive(Deserialize)]
struct Feed {
    #[serde(rename = "entry", default)]
    entries: Vec<FeedEntry>,
}

#[derive(Deserialize)]
struct FeedEntry {
    title: String,
    updated: String,
    summary: String,
}

fn atom(value: &str) -> Option<Reading> {
    use quick_xml::events::Event;
    if value.contains("<!DOCTYPE") {
        return None;
    }
    let mut reader = quick_xml::Reader::from_str(value);
    reader.config_mut().trim_text(true);
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) if start.local_name().as_ref() == b"feed" => break,
            Event::Decl(_) | Event::Comment(_) => (),
            _ => return None,
        }
    }
    let mut deserializer = quick_xml::de::Deserializer::from_str(value);
    let feed = Feed::deserialize(&mut deserializer).ok()?;
    if !deserializer.is_empty() || feed.entries.is_empty() {
        return None;
    }
    let mut entries = feed
        .entries
        .into_iter()
        .map(|entry| Some((timestamp(&entry.updated)?, entry)))
        .collect::<Option<Vec<_>>>()?;
    entries.sort_by_key(|(updated, _)| std::cmp::Reverse(*updated));
    let mut result = Reading {
        updated: entries.first().map(|(updated, _)| *updated),
        ..Reading::default()
    };
    let mut headline_rank = Health::Operational;
    for (_, entry) in entries {
        if entry.title.trim().is_empty() {
            return None;
        }
        let phase = entry
            .summary
            .split_once("Status:</strong>")?
            .1
            .split('<')
            .next()?
            .trim()
            .to_ascii_lowercase();
        if matches!(
            phase.as_str(),
            "resolved" | "completed" | "postmortem" | "canceled" | "cancelled"
        ) {
            continue;
        }
        if phase.is_empty() {
            return None;
        }
        let title = entry.title.to_ascii_lowercase();
        if title.contains("maintenance") || title.contains("维护") {
            if matches!(phase.as_str(), "scheduled" | "upcoming" | "not_started") {
                result.scheduled_maintenance += 1;
            } else {
                result.maintenance_active = true;
            }
            continue;
        }
        let impact = if [
            "outage",
            "unavailable",
            "not available",
            "中断",
            "不可用",
            "宕机",
        ]
        .iter()
        .any(|part| title.contains(part))
        {
            Health::Outage
        } else {
            Health::Degraded
        };
        result.health = result.health.max(impact);
        result.incidents += 1;
        if impact > headline_rank {
            headline_rank = impact;
            result.incident = Some(display_text(&entry.title));
        }
        if let Some((_, names)) = entry.summary.split_once("Affected components:</strong>") {
            for name in names.split('<').next()?.split(',') {
                result.affect(impact, name);
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn providers_use_each_official_response_shape() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../benchmarks/provider_status_fixtures.json"
        ))
        .unwrap();
        let expected = [
            Some(Health::Degraded),
            Some(Health::Operational),
            Some(Health::Outage),
            Some(Health::Operational),
            Some(Health::Operational),
            Some(Health::Outage),
            Some(Health::Degraded),
            Some(Health::Outage),
            Some(Health::Outage),
            None,
            Some(Health::Operational),
            Some(Health::Operational),
        ];
        assert_eq!(fixture.as_object().unwrap().len(), expected.len());
        for (provider, expected) in PROVIDERS.iter().zip(expected) {
            let payload = &fixture[provider.id];
            assert!(!payload.is_null(), "{}", provider.id);
            let body = payload
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| payload.to_string());
            let reading = provider.read(body.as_bytes());
            assert_eq!(reading.map(|row| row.health), expected, "{}", provider.id);
        }
    }

    #[test]
    fn a_page_describes_itself_and_a_part_of_it_does_not() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../benchmarks/provider_status_fixtures.json"
        ))
        .unwrap();
        let mut page = fixture["github"].clone();
        page["status"]["description"] = "Partially Degraded Service".into();
        let whole = statuspage(&page, &[]).unwrap();
        assert_eq!(whole.summary(), "Partially Degraded Service");
        let part = statuspage(&page, COPILOT).unwrap();
        assert_eq!(part.summary, None);
        assert_eq!(part.health, Health::Degraded);
        assert_eq!(part.summary(), "Degraded Performance");
    }

    #[test]
    fn shared_pages_exclude_unrelated_incidents_and_fail_when_scope_is_incomplete() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../benchmarks/provider_status_fixtures.json"
        ))
        .unwrap();
        let copilot = statuspage(&fixture["github"], COPILOT).unwrap();
        assert_eq!(copilot.components, ["Copilot"]);
        assert_eq!(copilot.incident.as_deref(), Some("Copilot latency"));
        assert_eq!(copilot.incidents, 1);
        let cursor = statuspage(&fixture["cursor"], CURSOR).unwrap();
        assert_eq!(cursor.health, Health::Operational);
        assert_eq!(cursor.incidents, 0);
        assert!(cursor.components.is_empty());

        let mut broken = fixture["cursor"].clone();
        broken["components"].as_array_mut().unwrap().remove(0);
        assert!(statuspage(&broken, CURSOR).is_none());
        let mut broken = fixture["github"].clone();
        broken["incidents"][1]["components"] = json!([]);
        assert!(statuspage(&broken, COPILOT).is_none());
    }

    #[test]
    fn invalid_and_stale_responses_do_not_look_healthy() {
        assert!(statuspage(&json!({ "status": { "indicator": "unexpected" } }), &[]).is_none());
        assert!(instatus(&json!({ "page": { "status": "UNKNOWN" } })).is_none());
        assert!(opencode(&json!({ "status": "operational", "stale": true })).is_none());
        assert!(opencode(&json!({ "status": "operational", "components": [null] })).is_none());
        assert!(atom("<feed></feed>").is_none());
        assert!(atom("<feed><entry>").is_none());
        assert!(atom("<!DOCTYPE feed [<!ENTITY extra 'text'>]><feed></feed>").is_none());
        assert_eq!(display_text("a\u{202e}b\nc"), "abc");
        assert_eq!(display_text(&"é".repeat(181)).chars().count(), 180);
    }

    #[test]
    fn ongoing_maintenance_is_distinct_from_planned_maintenance() {
        let statuspage = statuspage(
            &json!({
                "status": {"indicator": "maintenance"},
                "scheduled_maintenances": [
                    {"status": "in_progress"}, {"status": "scheduled"}, {"status": "completed"}
                ]
            }),
            &[],
        )
        .unwrap();
        assert!(statuspage.maintenance_active);
        assert_eq!(statuspage.scheduled_maintenance, 1);
        assert!(
            instatus(&json!({"page":{"status":"ALLUNDERMAINTENANCE"}}))
                .unwrap()
                .maintenance_active
        );
        let active = "<feed><entry><title>Database maintenance</title><updated>2026-10-01T12:00:00Z</updated><summary>&lt;strong&gt;Status:&lt;/strong&gt; In Progress</summary></entry></feed>";
        let reading = atom(active).unwrap();
        assert!(reading.maintenance_active);
        assert_eq!(reading.scheduled_maintenance, 0);
    }
}

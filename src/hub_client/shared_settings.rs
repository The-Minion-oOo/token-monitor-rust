use super::{Client, Endpoint, INITIAL_WAIT, get_json, read_json};
use crate::hub::shared_settings::{Document, Kind};
use reqwest::{StatusCode, header};
use serde_json::{Value, json};

const LIMIT: usize = 2 * 1024 * 1024;

pub(crate) struct SettingsRequest {
    pub kind: Kind,
    pub tag: u64,
    pub edit: Option<(u64, Value)>,
}

pub(crate) enum SettingsOutcome {
    Read(Document),
    Saved(Document),
    Conflict(Document),
}

pub(crate) type SettingsReply = (Kind, u64, Result<SettingsOutcome, &'static str>);

async fn execute(
    client: &Client,
    endpoint: &Endpoint,
    request: &SettingsRequest,
) -> Result<SettingsOutcome, &'static str> {
    let url = endpoint.resource(&["sync", "settings", request.kind.key()]);
    let Some((base, value)) = &request.edit else {
        let report: Document = get_json(client, endpoint, url, LIMIT).await?;
        return validate(request.kind, report).map(SettingsOutcome::Read);
    };
    let mut reply = client
        .put(url)
        .header(header::AUTHORIZATION, endpoint.authorization.clone())
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/json")
        .timeout(INITIAL_WAIT)
        .body(json!({"baseRevision":base,"value":value}).to_string())
        .send()
        .await
        .map_err(|_| "Could not save the shared setting.")?;
    let conflict = reply.status() == StatusCode::CONFLICT;
    if !reply.status().is_success() && !conflict {
        return Err("The Hub rejected the shared setting.");
    }
    let document = validate(request.kind, read_json(&mut reply, LIMIT).await?)?;
    Ok(if conflict {
        SettingsOutcome::Conflict(document)
    } else {
        SettingsOutcome::Saved(document)
    })
}

fn validate(kind: Kind, mut document: Document) -> Result<Document, &'static str> {
    if document.version != 1 || document.revision > (1 << 53) - 1 {
        return Err("The Hub returned an unsupported shared setting.");
    }
    if document.revision == 0 {
        if !document.value.is_null() {
            return Err("The Hub returned an invalid shared setting.");
        }
    } else {
        document.value = kind.normalize(&document.value)?;
    }
    Ok(document)
}

pub(super) async fn fetch(
    client: &Client,
    endpoint: &Endpoint,
    request: SettingsRequest,
) -> SettingsReply {
    let result = execute(client, endpoint, &request).await;
    (request.kind, request.tag, result)
}

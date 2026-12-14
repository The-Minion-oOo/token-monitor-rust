use super::{Client, Endpoint, INITIAL_WAIT, read_json};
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
    Unsupported,
    Denied,
}

pub(crate) type SettingsReply = (Kind, u64, Result<SettingsOutcome, &'static str>);

async fn execute(
    client: &Client,
    endpoint: &Endpoint,
    request: &SettingsRequest,
) -> Result<SettingsOutcome, &'static str> {
    let url = endpoint.resource(&["sync", "settings", request.kind.key()]);
    let writing = request.edit.is_some();
    let outgoing = if let Some((base, value)) = &request.edit {
        client
            .put(url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(json!({"baseRevision":base,"value":value}).to_string())
    } else {
        client.get(url)
    };
    let mut reply = outgoing
        .header(header::AUTHORIZATION, endpoint.authorization.clone())
        .header(header::ACCEPT, "application/json")
        .timeout(INITIAL_WAIT)
        .send()
        .await
        .map_err(|_| "Could not reach the Hub to check the shared setting.")?;
    let status = reply.status();
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Ok(SettingsOutcome::Denied),
        StatusCode::NOT_FOUND => return Ok(SettingsOutcome::Unsupported),
        StatusCode::BAD_REQUEST if !writing => return Ok(SettingsOutcome::Unsupported),
        _ => (),
    }
    let conflict = writing && status == StatusCode::CONFLICT;
    if !status.is_success() && !conflict {
        return Err("The Hub rejected the shared setting.");
    }
    let document = validate(request.kind, read_json(&mut reply, LIMIT).await?)?;
    Ok(match (writing, conflict) {
        (_, true) => SettingsOutcome::Conflict(document),
        (true, false) => SettingsOutcome::Saved(document),
        _ => SettingsOutcome::Read(document),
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

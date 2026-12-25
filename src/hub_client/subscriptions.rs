use super::{Client, Endpoint, INITIAL_WAIT, mpsc, read_json};
use crate::hub::subscriptions::{Document, Exchange, Refused, VERSION, normalize};
use reqwest::{StatusCode, header};
use serde_json::{Value, json};

const LIMIT: usize = 16 * 1024 * 1024;

pub(super) async fn run(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: mpsc::Receiver<Exchange>,
    wake: &impl Fn(),
) {
    while let Some(request) = requests.recv().await {
        let result = match request.edit {
            Some((list, base)) => write(client, endpoint, &list, &base).await,
            None => read(client, endpoint).await,
        };
        let _ = request.answer.send(result);
        wake();
    }
}

async fn read(client: &Client, endpoint: &Endpoint) -> Result<Document, Refused> {
    let mut reply = client
        .get(endpoint.resource(&["subscriptions"]))
        .header(header::AUTHORIZATION, endpoint.authorization.clone())
        .header(header::ACCEPT, "application/json")
        .timeout(INITIAL_WAIT)
        .send()
        .await
        .map_err(|_| Refused::Unreachable)?;
    match reply.status() {
        StatusCode::OK => (),
        StatusCode::NOT_FOUND => return Err(Refused::Outdated),
        StatusCode::UNAUTHORIZED => return Err(Refused::Rejected),
        _ => return Err(Refused::Unreachable),
    }
    let body = read_json(&mut reply, LIMIT).await;
    let list = body.ok().and_then(|body| document(&body, true));
    list.ok_or(Refused::Unconfirmed)
}

async fn write(
    client: &Client,
    endpoint: &Endpoint,
    list: &[Value],
    base: &str,
) -> Result<Document, Refused> {
    // The route from before version 2 would drop plan history and the look of custom services.
    let mut reply = client
        .put(endpoint.resource(&["v2", "subscriptions"]))
        .header(header::AUTHORIZATION, endpoint.authorization.clone())
        .header(header::ACCEPT, "application/json")
        .header(header::CONTENT_TYPE, "application/json")
        .timeout(INITIAL_WAIT)
        .body(json!({"subscriptions":list,"baseUpdatedAt":base}).to_string())
        .send()
        .await
        .map_err(|_| Refused::Unreachable)?;
    let status = reply.status();
    if !status.is_success() && status != StatusCode::CONFLICT {
        return Err(match status {
            StatusCode::NOT_FOUND | StatusCode::UPGRADE_REQUIRED => Refused::Outdated,
            _ => Refused::Rejected,
        });
    }
    let body = read_json(&mut reply, LIMIT).await;
    let list = body.ok().and_then(|body| document(&body, false));
    if status == StatusCode::CONFLICT {
        return Err(Refused::Stale(list));
    }
    list.ok_or(Refused::Unconfirmed)
}

/// A successful answer alone doesn't confirm a list. Only the first read may return one that was
/// never written.
fn document(body: &Value, reading: bool) -> Option<Document> {
    if body["version"]
        .as_u64()
        .is_some_and(|saved| saved > VERSION)
    {
        return None;
    }
    let updated_at = body["updatedAt"].as_str()?.to_owned();
    let list = body["subscriptions"].as_array()?;
    let named = |record: &Value| record["id"].as_str().is_some_and(|id| !id.is_empty());
    if !list.iter().all(named) || updated_at.is_empty() && !(reading && list.is_empty()) {
        return None;
    }
    // A record lost here would be erased from the Hub by the next change.
    let subscriptions = normalize(list).ok()?;
    (subscriptions.len() == list.len()).then_some(Document {
        version: VERSION,
        updated_at,
        subscriptions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_list_with_a_version_is_accepted() {
        let record = json!({"id":"a","provider":"codex","startDate":"2026-01-01"});
        let body = |updated: Value, list: Value| json!({"ok":true,"version":2,"updatedAt":updated,"subscriptions":list});
        let accepted = body(json!("v1"), json!([record]));
        for reading in [true, false] {
            let list = document(&accepted, reading).unwrap();
            assert_eq!(
                (list.updated_at.as_str(), list.subscriptions.len()),
                ("v1", 1)
            );
        }
        let unwritten = body(json!(""), json!([]));
        assert!(document(&unwritten, true).is_some());
        assert!(document(&unwritten, false).is_none());
        let mut newer = accepted.clone();
        newer["version"] = 3.into();
        for refused in [
            newer,
            json!({"ok":true}),
            body(Value::Null, json!([record])),
            body(json!(""), json!([record])),
            body(json!("v1"), json!({})),
            body(json!("v1"), json!([record, {"provider":"codex"}])),
            body(json!("v1"), json!([record, {"id":"b","provider":"codex"}])),
        ] {
            assert!(document(&refused, true).is_none(), "{refused}");
        }
    }
}

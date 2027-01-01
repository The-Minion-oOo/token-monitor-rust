use super::{Client, Endpoint, read_json};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde_json::{Value, json};
use std::io;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(12);
const MAX_POLICY_BYTES: usize = 4096;
const MAX_GENERATION: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Intent {
    Probe,
    Claim,
    Renew,
    Revoke,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Available,
    Granted(u64),
    Cleared,
    OwnerChanged,
    Unsupported,
    Unauthorized,
    Waiting,
}

pub(crate) struct Job {
    pub endpoint: Endpoint,
    pub profile: u64,
    pub device: String,
    pub owner: String,
    pub intent: Intent,
}

pub(crate) struct Report {
    pub profile: u64,
    pub owner: String,
    pub intent: Intent,
    pub outcome: Outcome,
}

pub(crate) struct Worker {
    requests: mpsc::SyncSender<Job>,
    replies: mpsc::Receiver<Report>,
}

impl Worker {
    pub(crate) fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (requests, jobs) = mpsc::sync_channel::<Job>(1);
        let (replies, results) = mpsc::channel();
        thread::Builder::new()
            .name("token-monitor-title-consent".to_owned())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                while let Ok(job) = jobs.recv() {
                    // Jobs can be for different Hubs, and each has its own route.
                    let client = crate::outbound::current()
                        .hub_client(&job.endpoint.stream)
                        .connect_timeout(Duration::from_secs(8))
                        .build();
                    let outcome = match (&runtime, &client) {
                        (Ok(runtime), Ok(client)) => runtime.block_on(async {
                            // Uploads have an address already, so only a job looks for one.
                            if super::find::find(client, &job.endpoint).await.is_some() {
                                return Outcome::Waiting;
                            }
                            policy(client, &job.endpoint, &job.device, &job.owner, job.intent).await
                        }),
                        _ => Outcome::Waiting,
                    };
                    if replies
                        .send(Report {
                            profile: job.profile,
                            owner: job.owner,
                            intent: job.intent,
                            outcome,
                        })
                        .is_err()
                    {
                        return;
                    }
                    wake();
                }
            })?;
        Ok(Self {
            requests,
            replies: results,
        })
    }

    pub(crate) fn send(&self, job: Job) -> bool {
        self.requests.try_send(job).is_ok()
    }

    pub(crate) fn reply(&self) -> Option<Report> {
        self.replies.try_recv().ok()
    }
}

pub(crate) async fn policy(
    client: &Client,
    endpoint: &Endpoint,
    device: &str,
    owner: &str,
    intent: Intent,
) -> Outcome {
    let enabled = match capability(client, endpoint).await {
        Ok(enabled) => enabled,
        Err(error) => return error,
    };
    if intent != Intent::Revoke && !enabled {
        return Outcome::Unsupported;
    }
    let body = match intent {
        Intent::Probe => return Outcome::Available,
        Intent::Claim => json!({"enabled":true,"owner":owner,"claim":true}),
        Intent::Renew => json!({"enabled":true,"owner":owner}),
        Intent::Revoke => json!({"enabled":false,"owner":owner}),
    };
    let response = client
        .put(endpoint.resource(&["sync", "titles", device]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .timeout(WAIT)
        .body(body.to_string())
        .send()
        .await;
    let Ok(mut response) = response else {
        return Outcome::Waiting;
    };
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED {
        return Outcome::Unauthorized;
    }
    let Ok(body) = read_json::<Value>(&mut response, MAX_POLICY_BYTES).await else {
        return Outcome::Waiting;
    };
    if status == StatusCode::FORBIDDEN && body["error"] == "title_owner_changed" {
        return Outcome::OwnerChanged;
    }
    if status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND {
        return Outcome::Unsupported;
    }
    if status != StatusCode::OK || body["ok"] != true {
        return Outcome::Waiting;
    }
    if intent == Intent::Revoke {
        return if body["enabled"].is_boolean()
            && body["owner"].is_null()
            && body["generation"]
                .as_u64()
                .is_some_and(|n| n <= MAX_GENERATION)
        {
            Outcome::Cleared
        } else {
            Outcome::Waiting
        };
    }
    if body["owner"] == owner
        && body["enabled"] == true
        && let Some(generation) = body["generation"]
            .as_u64()
            .filter(|n| (1..=MAX_GENERATION).contains(n))
    {
        return Outcome::Granted(generation);
    }
    Outcome::Waiting
}

async fn capability(client: &Client, endpoint: &Endpoint) -> Result<bool, Outcome> {
    let mut response = client
        .get(endpoint.resource(&["sync", "content"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .timeout(WAIT)
        .send()
        .await
        .map_err(|_| Outcome::Waiting)?;
    match response.status() {
        StatusCode::OK => (),
        StatusCode::UNAUTHORIZED => return Err(Outcome::Unauthorized),
        StatusCode::NOT_FOUND => return Err(Outcome::Unsupported),
        _ => return Err(Outcome::Waiting),
    }
    let body: Value = read_json(&mut response, MAX_POLICY_BYTES)
        .await
        .map_err(|_| Outcome::Waiting)?;
    if body["ok"] == true
        && body["version"] == 1
        && body["sharedSettings"] == true
        && body["sessionTitles"]["scopedCleanup"] == true
        && let Some(enabled) = body["sessionTitles"]["enabled"].as_bool()
    {
        Ok(enabled)
    } else {
        Err(Outcome::Unsupported)
    }
}

#[cfg(all(test, desktop))]
mod tests {
    use super::*;
    use crate::hub::{Hub, HubSettings};

    #[test]
    fn a_worker_follows_the_title_choice_of_each_hub() {
        let root = tempfile::tempdir().unwrap();
        let hub = |name: &str, titles| {
            let profile = root.path().join(name);
            std::fs::create_dir(&profile).unwrap();
            let settings = HubSettings::new("127.0.0.1:0", "generated-secret".into()).unwrap();
            Hub::start(settings.in_profile(&profile).with_session_titles(titles)).unwrap()
        };
        let hubs = [hub("on", true), hub("off", false)];
        let (wake, woken) = mpsc::channel();
        let worker = Worker::start(move || wake.send(()).unwrap()).unwrap();
        let probe = |hub: &Hub| {
            let address = format!("http://{}", hub.address);
            assert!(worker.send(Job {
                endpoint: Endpoint::new(&address, "generated-secret").unwrap(),
                profile: 1,
                device: "generated-device".into(),
                owner: "generated-owner".into(),
                intent: Intent::Probe,
            }));
            woken.recv_timeout(Duration::from_secs(10)).unwrap();
            worker.reply().unwrap().outcome
        };
        assert_eq!(probe(&hubs[0]), Outcome::Available);
        assert_eq!(probe(&hubs[1]), Outcome::Unsupported);
        hubs[0].accept_session_titles(false);
        assert_eq!(probe(&hubs[0]), Outcome::Unsupported);
    }
}

//! Takes sessions and the names of projects back from a Hub that gets no more usage from this
//! computer, and removes this computer where it has an ID that it no longer uses.

use super::sender::{SessionPages, Upload, deliver};
use super::{Client, Endpoint, MAX_FRAME, delete_device, get_json};
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::io;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub(crate) struct Job {
    pub endpoint: Endpoint,
    /// The saved entry that this job belongs to.
    pub key: String,
    pub device: String,
    /// The Hub shall forget the device and not only its names.
    pub removes: bool,
    /// The last totals of this computer without sessions and projects, if they are known.
    pub summary: Option<Bytes>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    /// The Hub doesn't have the device, or took totals without sessions and names for it.
    Cleared,
    /// The Hub removed the device. The next look tells whether it stayed away.
    Sent,
    Waiting,
}

pub(crate) struct Worker {
    requests: mpsc::SyncSender<Job>,
    replies: mpsc::Receiver<(String, Outcome)>,
}

impl Worker {
    pub(crate) fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (requests, jobs) = mpsc::sync_channel::<Job>(1);
        let (replies, results) = mpsc::channel();
        thread::Builder::new()
            .name("token-monitor-name-removal".to_owned())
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
                        (Ok(runtime), Ok(client)) => runtime.block_on(remove(client, &job)),
                        _ => Outcome::Waiting,
                    };
                    if replies.send((job.key, outcome)).is_err() {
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

    pub(crate) fn reply(&self) -> Option<(String, Outcome)> {
        self.replies.try_recv().ok()
    }
}

async fn remove(client: &Client, job: &Job) -> Outcome {
    if super::find::find(client, &job.endpoint).await.is_some() {
        return Outcome::Waiting;
    }
    let url = job.endpoint.resource(&["devices"]);
    let Ok(body) = get_json::<Value>(client, &job.endpoint, url, MAX_FRAME).await else {
        return Outcome::Waiting;
    };
    let Some(devices) = body["devices"].as_array() else {
        return Outcome::Waiting;
    };
    // A removed device must not come back through this summary.
    let Some(device) = devices.iter().find(|row| row["deviceId"] == *job.device) else {
        return Outcome::Cleared;
    };
    if job.removes {
        // The next look finds it again if an upload was still on its way.
        return match delete_device(client, &job.endpoint, &job.device).await {
            true => Outcome::Sent,
            false => Outcome::Waiting,
        };
    }
    let Some(summary) = &job.summary else {
        return Outcome::Waiting;
    };
    // An agent under the same ID can have sent newer totals, which took the place of the names. A
    // late upload of this app can have brought them back.
    let time = |device: &Value| {
        let time = device["updatedAt"].as_str()?;
        DateTime::parse_from_rfc3339(time).ok()
    };
    let known = serde_json::from_slice(summary).ok().as_ref().and_then(time);
    let mut bytes = summary.clone();
    if let Some(there) = time(device).filter(|there| known.is_some_and(|known| *there > known)) {
        if !has_names(device) {
            return Outcome::Cleared;
        }
        let Ok(mut newer) = serde_json::from_slice::<Value>(summary) else {
            return Outcome::Waiting;
        };
        let after = there + chrono::TimeDelta::milliseconds(1);
        newer["updatedAt"] = Value::from(after.to_rfc3339());
        bytes = newer.to_string().into();
    }
    let upload = Upload {
        device: job.device.as_str().into(),
        bytes,
        daily_without_live: None,
        daily_bytes: None,
        expires: Utc::now(),
        session_pages: SessionPages::Disabled,
        titles: None,
        arrived: Default::default(),
    };
    match deliver(client, &job.endpoint, &upload, None).await {
        // Not every Hub says what it has now. Its answer is the only sign that they all give.
        Ok(_) => Outcome::Cleared,
        Err(_) => Outcome::Waiting,
    }
}

/// Whether a Hub lists projects or sessions for a device.
fn has_names(device: &Value) -> bool {
    let named = |(key, value): (&String, &Value)| {
        let list = matches!(key.as_str(), "projects" | "sessions");
        (list && (value.as_object()).is_some_and(|list| !list.is_empty())) || has_names(value)
    };
    device.as_object().is_some_and(|all| all.iter().any(named))
}

#[cfg(all(test, desktop))]
mod tests {
    use super::*;
    use crate::hub::{Hub, HubSettings};
    use serde_json::json;

    #[test]
    fn the_last_summary_takes_the_names_back_and_keeps_the_totals() {
        let secret = "generated-secret";
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", secret.into()).unwrap()).unwrap();
        let address = format!("http://{}", hub.address);
        let day = chrono::Local::now().date_naive();
        let empty = crate::usage::Snapshot {
            day,
            total: 0,
            tools: Default::default(),
            sessions: Vec::new(),
        };
        hub.publish_and_wait(&empty, Utc::now(), false);
        let summary = |names: bool| {
            let mut device = json!({
                "deviceId": "laptop", "updatedAt": Utc::now(),
                "periods": {"allTime": {"totalTokens": 70, "clients": {"codex": 70}}},
                "periodWindows": {"today": {"key": day}},
            });
            if names {
                device["periods"]["allTime"]["projects"] =
                    json!({"shop": {"label": "Shop", "tokens": 70}});
            }
            Bytes::from(device.to_string())
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let job = |summary| Job {
            endpoint: Endpoint::new(&address, secret).unwrap(),
            key: "saved".into(),
            device: "laptop".into(),
            removes: false,
            summary: Some(summary),
        };
        let remove = || runtime.block_on(super::remove(&client, &job(summary(false))));
        let device = || {
            let endpoint = Endpoint::new(&address, secret).unwrap();
            let url = endpoint.resource(&["devices"]);
            let read = get_json::<Value>(&client, &endpoint, url, MAX_FRAME);
            let devices = runtime.block_on(read).unwrap()["devices"].take();
            let device =
                (devices.as_array().unwrap().iter()).find(|row| row["deviceId"] == "laptop");
            device.cloned().unwrap_or_default()
        };
        // Nothing is known of this device, and it stays that way.
        assert_eq!(remove(), Outcome::Cleared);
        assert_eq!(device(), Value::Null);

        let upload = Upload {
            device: "laptop".into(),
            bytes: summary(true),
            daily_without_live: None,
            daily_bytes: None,
            expires: Utc::now(),
            session_pages: SessionPages::Disabled,
            titles: None,
            arrived: Default::default(),
        };
        let named = job(summary(true));
        let sent = deliver(&client, &named.endpoint, &upload, None);
        assert!(runtime.block_on(sent).is_ok());
        assert!(device().to_string().contains("Shop"));
        // This Hub doesn't say that it has no names, and one answer is enough all the same.
        assert_eq!(remove(), Outcome::Cleared);
        let kept = device();
        assert_eq!(kept["projectsEnabled"], Value::Null);
        assert!(!kept.to_string().contains("Shop"));
        assert_eq!(kept["periods"]["allTime"]["totalTokens"], 70);

        // An agent's newer totals stay as they are.
        let mut newer: Value = serde_json::from_slice(&summary(false)).unwrap();
        let late = Utc::now() + chrono::TimeDelta::milliseconds(1);
        newer["updatedAt"] = json!(late);
        newer["periods"]["allTime"]["totalTokens"] = 90.into();
        let upload = Upload {
            bytes: newer.to_string().into(),
            ..upload
        };
        assert!(
            runtime
                .block_on(deliver(&client, &named.endpoint, &upload, None))
                .is_ok()
        );
        let old = json!({"deviceId": "laptop", "updatedAt": late - chrono::TimeDelta::hours(1),
            "periods": {"allTime": {"totalTokens": 70}}});
        let kept = runtime.block_on(super::remove(&client, &job(old.to_string().into())));
        assert_eq!(kept, Outcome::Cleared);
        assert_eq!(device()["periods"]["allTime"]["totalTokens"], 90);

        // An upload that was still on its way brought the names back after the last totals.
        let mut late: Value = serde_json::from_slice(&summary(true)).unwrap();
        late["updatedAt"] = json!(Utc::now() + chrono::TimeDelta::seconds(5));
        let upload = Upload {
            bytes: late.to_string().into(),
            ..upload
        };
        let sent = deliver(&client, &named.endpoint, &upload, None);
        assert!(runtime.block_on(sent).is_ok());
        assert!(device().to_string().contains("Shop"));
        assert_eq!(remove(), Outcome::Cleared);
        assert!(!device().to_string().contains("Shop"));

        // Under an earlier ID the whole device goes, and the next look confirms it.
        let old = Job {
            removes: true,
            summary: None,
            ..job(Bytes::new())
        };
        for outcome in [Outcome::Sent, Outcome::Cleared] {
            assert_eq!(runtime.block_on(super::remove(&client, &old)), outcome);
            assert_eq!(device(), Value::Null);
        }

        drop(hub);
        assert_eq!(remove(), Outcome::Waiting);
    }
}

//! Takes sessions and the names of projects back from a Hub that gets no more usage from this
//! computer, and removes this computer where it has an ID that it no longer uses.

use super::sender::{SessionPages, Upload, deliver};
use super::{Client, Endpoint, MAX_FRAME, delete_device, get_json};
use axum::body::Bytes;
use chrono::Utc;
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
    let url = job.endpoint.resource(&["devices"]);
    let Ok(body) = get_json::<Value>(client, &job.endpoint, url, MAX_FRAME).await else {
        return Outcome::Waiting;
    };
    let Some(devices) = body["devices"].as_array() else {
        return Outcome::Waiting;
    };
    // A removed device must not come back through this summary.
    if (devices.iter()).all(|row| row["deviceId"] != *job.device) {
        return Outcome::Cleared;
    }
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
    let upload = Upload {
        device: job.device.as_str().into(),
        bytes: summary.clone(),
        daily_bytes: None,
        expires: Utc::now(),
        session_pages: SessionPages::Disabled,
        titles: None,
    };
    match deliver(client, &job.endpoint, &upload, false).await {
        // Not every Hub says what it has now. Its answer is the only sign that they all give.
        Ok(_) => Outcome::Cleared,
        Err(_) => Outcome::Waiting,
    }
}

#[cfg(all(test, windows))]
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
            daily_bytes: None,
            expires: Utc::now(),
            session_pages: SessionPages::Disabled,
            titles: None,
        };
        let named = job(summary(true));
        let sent = deliver(&client, &named.endpoint, &upload, false);
        assert!(runtime.block_on(sent).is_ok());
        assert!(device().to_string().contains("Shop"));
        // This Hub doesn't say that it has no names, and one answer is enough all the same.
        assert_eq!(remove(), Outcome::Cleared);
        let kept = device();
        assert_eq!(kept["projectsEnabled"], Value::Null);
        assert!(!kept.to_string().contains("Shop"));
        assert_eq!(kept["periods"]["allTime"]["totalTokens"], 70);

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

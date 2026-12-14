use crate::hub_endpoint::{Endpoint, read_json};
use eframe::egui::Context;
use secret_service::{EncryptionType, SecretService};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::{mpsc as async_channel, oneshot};
use zeroize::Zeroizing;

use super::APP_ID;

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum State {
    #[default]
    Unknown,
    Missing,
    Stored,
    Connected,
    Rejected,
    KeyringLocked,
    KeyringUnavailable,
    Duplicate,
    HubUnavailable,
    TimedOut,
}

impl State {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Missing => "No token is saved for this Hub.",
            Self::Stored => "The token is saved in your desktop keyring.",
            Self::Connected => "The Hub accepted the saved token.",
            Self::Rejected => "The Hub rejected the saved token.",
            Self::KeyringLocked => "Unlock your desktop keyring and try again.",
            Self::KeyringUnavailable => "The desktop keyring is unavailable.",
            Self::Duplicate => "The desktop keyring contains conflicting entries for this Hub.",
            Self::HubUnavailable => "Could not verify the Hub connection.",
            Self::TimedOut => "The Hub or desktop keyring took too long to respond.",
        }
    }
}

pub(super) enum Operation {
    Inspect,
    Save(Zeroizing<String>),
    Forget,
    Test,
}

struct Job {
    address: String,
    operation: Operation,
}

#[derive(Deserialize)]
struct HubCapabilities {
    ok: bool,
    version: u64,
}

async fn check_hub(address: &str, secret: &[u8]) -> State {
    let endpoint = std::str::from_utf8(secret)
        .ok()
        .and_then(|secret| Endpoint::new(address, secret).ok());
    let Some(endpoint) = endpoint else {
        return State::Rejected;
    };
    let Ok(client) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(TIMEOUT)
        .build()
    else {
        return State::HubUnavailable;
    };
    let url = endpoint.resource(&["sync", "content"]);
    let Ok(mut response) = client
        .get(url)
        .header(reqwest::header::AUTHORIZATION, endpoint.authorization)
        .send()
        .await
    else {
        return State::HubUnavailable;
    };
    match response.status() {
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => State::Rejected,
        reqwest::StatusCode::OK => {
            match read_json::<HubCapabilities>(&mut response, 16 * 1024).await {
                Ok(HubCapabilities {
                    ok: true,
                    version: 1,
                }) => State::Connected,
                _ => State::HubUnavailable,
            }
        }
        _ => State::HubUnavailable,
    }
}

async fn execute(profile: &str, job: Job) -> Result<State, secret_service::Error> {
    let keyring = SecretService::connect(EncryptionType::Dh).await?;
    let collection = keyring.get_default_collection().await?;
    if collection.is_locked().await? {
        return Ok(State::KeyringLocked);
    }
    let address_hash = format!("{:x}", Sha256::digest(job.address.as_bytes()));
    let attributes = HashMap::from([
        ("application", APP_ID),
        ("profile", profile),
        ("hub", address_hash.as_str()),
    ]);
    let items = collection.search_items(attributes.clone()).await?;
    let item = match items.as_slice() {
        [] => None,
        [item] if item.is_locked().await? => return Ok(State::KeyringLocked),
        [item] => Some(item),
        _ => return Ok(State::Duplicate),
    };
    match (job.operation, item) {
        (Operation::Inspect, Some(_)) => Ok(State::Stored),
        (Operation::Save(secret), Some(item)) => {
            item.set_secret(secret.as_bytes(), "text/plain").await?;
            Ok(State::Stored)
        }
        (Operation::Save(secret), None) => {
            collection
                .create_item(
                    "Token Monitor Rust Hub",
                    attributes,
                    secret.as_bytes(),
                    true,
                    "text/plain",
                )
                .await?;
            Ok(State::Stored)
        }
        (Operation::Forget, Some(item)) => {
            item.delete().await?;
            Ok(State::Missing)
        }
        (Operation::Test, Some(item)) => {
            let secret = Zeroizing::new(item.get_secret().await?);
            Ok(check_hub(&job.address, &secret).await)
        }
        (_, None) => Ok(State::Missing),
    }
}

pub(super) struct Worker {
    sender: async_channel::Sender<Job>,
    pub(super) results: Receiver<(String, State)>,
    stop: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start(ctx: Context, profile: &Path) -> io::Result<Self> {
        let profile = format!(
            "{:x}",
            Sha256::digest(profile.canonicalize()?.as_os_str().as_encoded_bytes())
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (sender, mut jobs) = async_channel::channel::<Job>(1);
        let (send, results) = mpsc::channel();
        let (stop, mut closing) = oneshot::channel();
        let worker = thread::Builder::new().name("desktop keyring".into()).spawn(move || {
            runtime.block_on(async {
                loop {
                    let job = tokio::select! {
                        biased;
                        _ = &mut closing => return,
                        job = jobs.recv() => job,
                    };
                    let Some(job) = job else { return };
                    let address = job.address.clone();
                    let result = tokio::select! {
                        biased;
                        _ = &mut closing => return,
                        result = tokio::time::timeout(TIMEOUT * 2, execute(&profile, job)) => result,
                    };
                    let state = match result {
                        Ok(Ok(state)) => state,
                        Ok(Err(_)) => State::KeyringUnavailable,
                        Err(_) => State::TimedOut,
                    };
                    if send.send((address, state)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        })?;
        Ok(Self {
            sender,
            results,
            stop: Some(stop),
            worker: Some(worker),
        })
    }

    pub(super) fn send(&self, address: &str, operation: Operation) -> bool {
        self.sender
            .try_send(Job {
                address: address.into(),
                operation,
            })
            .is_ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

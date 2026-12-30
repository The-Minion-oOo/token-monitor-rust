//! Follows tasks on OpenAI's app server while they run, with the sign-in of Codex. It lists tasks,
//! subscribes to those that run here and reads their token counts. It never starts a turn,
//! answers a question or changes a setting, and drops everything else that the server tells.

use super::socket::{Socket, connect};
use super::{Choice, Ledger, Reading, Task, executors, folder};
use crate::platform::open_alone;
use crate::transcripts::{Unread, is_conversation_uuid, tasks_started_here};
use crate::usage::wsl::path_is_available;
use crate::usage::{Config, Tool};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use reqwest::Upgraded;
use reqwest::header::{HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};
use zeroize::Zeroizing;

/// The tests wait 40 times shorter, which leaves a slow computer some time.
const fn wait(seconds: u64) -> Duration {
    Duration::from_millis(seconds * if cfg!(test) { 25 } else { 1000 })
}

const SERVER: &str = "https://codex-cloud-backend.chatgpt.com/";
/// How often tasks are listed while one runs. The server tells when another one starts.
const POLL: Duration = wait(5);
/// How often tasks are listed while none runs, and how often this computer is checked for
/// something that can run one. The server tells when something that ran one is gone.
const IDLE: Duration = wait(30);
/// The longest wait after failures in a row.
const LONGEST: Duration = wait(600);
pub(super) const ANSWER: Duration = wait(15);
/// The sign-in of Codex takes a few kilobytes.
const SIGN_IN_LIMIT: u64 = 1024 * 1024;
/// Following a task again can load it on the server, so each attempt waits longer.
const RETRY: Duration = wait(30);

/// Who starts the tasks of the Chat and Work tabs, and what the server calls such a task.
const WORK: [(&str, &str); 3] = [
    ("codex_work_cca", "aeon_child"),
    ("codex_work_web", "user"),
    ("codex_work_desktop", "user"),
];
/// The same for a task in the cloud.
const CLOUD: (&str, &str) = ("codex_cloud", "user");

/// Records until it is dropped.
pub(in crate::usage) struct Observer {
    _stop: oneshot::Sender<()>,
}

impl Observer {
    pub(in crate::usage) fn start(config: &Config) -> Option<Self> {
        let choice = config.codex_work;
        if !config.tracks(Tool::Codex) || !(choice.collect || choice.cloud) {
            return None;
        }
        let (stop, stopped) = oneshot::channel();
        let config = config.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                runtime.block_on(async {
                    tokio::select! {
                        _ = stopped => {}
                        () = observe(&config, open) => {}
                    }
                });
            }
        });
        Some(Self { _stop: stop })
    }
}

/// Only one copy of the app records. The file stays locked while it is open.
fn lock(config: &Config) -> io::Result<File> {
    let folder = folder(config);
    fs::create_dir_all(&folder)?;
    open_alone(&folder.join("observer.lock"))
}

async fn observe<S: AsyncRead + AsyncWrite + Unpin>(
    config: &Config,
    open: impl AsyncFn(&SignIn) -> io::Result<Socket<S>>,
) {
    let _lock = loop {
        match lock(config) {
            Ok(lock) => break lock,
            Err(_) => sleep(IDLE).await,
        }
    };
    let mut ledger = Ledger::open(config);
    let mut retries = Retries::new();
    let mut account = String::new();
    let mut failures = 0;
    let mut started = Started::new(&config.codex_home);
    let saved = config.codex_home.join("auth.json");
    // The file with the sign-in that the server refused.
    let mut refused = None;
    loop {
        let file = path_is_available(&saved).then(|| stamp(&saved)).flatten();
        let access = (refused != Some(file))
            .then(|| Access::read(config, &mut started, None))
            .flatten();
        let Some(access) = access else {
            sleep(IDLE).await;
            continue;
        };
        if account != access.sign_in.account {
            account.clone_from(&access.sign_in.account);
            retries.clear();
        }
        match timeout(ANSWER, open(&access.sign_in)).await {
            Ok(Ok(socket)) => {
                let mut session = Session::new(socket, &mut ledger, &mut retries, access);
                let look = |before: &Access| Access::read(config, &mut started, Some(before));
                let ended = session.run(look).await;
                if session.connected {
                    failures = 0;
                }
                if ended.is_ok() {
                    continue;
                }
            }
            Ok(Err(error)) if error.kind() == io::ErrorKind::PermissionDenied => {
                refused = Some(file);
                continue;
            }
            _ => {}
        }
        sleep((POLL * 2_u32.pow(failures)).min(LONGEST)).await;
        failures = (failures + 1).min(7);
    }
}

/// Whose tasks can be read, and which of them count.
#[cfg_attr(test, derive(Clone))]
struct Access {
    sign_in: SignIn,
    choice: Choice,
    /// What can run a task here, and when that was looked up.
    environments: BTreeSet<String>,
    looked: Instant,
    /// The cloud tasks among these were started here.
    started: BTreeSet<String>,
}

impl Access {
    /// `None` when no task can count. A failed look at the processes changes nothing.
    fn read(config: &Config, started: &mut Started, before: Option<&Self>) -> Option<Self> {
        let choice = config.codex_work;
        let sign_in = SignIn::read(&config.codex_home)?;
        let recent = before.filter(|before| before.looked.elapsed() < IDLE);
        let mut access = Self {
            sign_in,
            choice,
            environments: BTreeSet::new(),
            looked: recent.map_or_else(Instant::now, |recent| recent.looked),
            started: BTreeSet::new(),
        };
        if choice.collect {
            let known = |access: &Self| access.environments.clone();
            access.environments = recent
                .map(known)
                .or_else(executors::environments)
                .or_else(|| before.map(known))
                .unwrap_or_default();
        }
        if choice.cloud {
            access.started.clone_from(started.read());
        }
        (!access.environments.is_empty() || !access.started.is_empty()).then_some(access)
    }

    fn originators(&self) -> Vec<&'static str> {
        let work = WORK.iter().filter(|_| self.choice.collect);
        let cloud = self.choice.cloud.then_some(&CLOUD);
        work.chain(cloud).map(|(name, _)| *name).collect()
    }
}

type Stamp = Option<(SystemTime, u64)>;

fn stamp(file: &Path) -> Stamp {
    let meta = fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The tasks that ChatGPT's app started on this computer. The server lists the cloud tasks of the
/// whole account, and each one must count on one computer only.
struct Started {
    file: PathBuf,
    /// The database and its log, as they were when it was read.
    stamp: Option<[Stamp; 2]>,
    tasks: BTreeSet<String>,
}

impl Started {
    fn new(codex_home: &Path) -> Self {
        Self {
            file: codex_home.join(".codex-global-state.sqlite"),
            stamp: None,
            tasks: BTreeSet::new(),
        }
    }

    fn read(&mut self) -> &BTreeSet<String> {
        let log = self.file.with_extension("sqlite-wal");
        let stamp = [&self.file, &log].map(|file| stamp(file));
        if self.stamp != Some(stamp) {
            let read = match stamp[0] {
                Some(_) => tasks_started_here(&self.file),
                None => Ok(BTreeSet::new()),
            };
            self.stamp = read.is_ok().then_some(stamp);
            match read {
                Ok(tasks) => self.tasks = tasks,
                Err(Unread::Locked) => {}
                Err(Unread::Failed) => self.tasks.clear(),
            }
        }
        &self.tasks
    }
}

/// The ChatGPT sign-in of Codex, which is only read. It has no `Debug`, so nothing can log it.
#[derive(PartialEq)]
#[cfg_attr(test, derive(Clone))]
struct SignIn {
    token: Zeroizing<String>,
    account: String,
}

#[derive(Deserialize)]
struct Saved<'a> {
    #[serde(borrow)]
    tokens: Tokens<'a>,
}

#[derive(Deserialize)]
struct Tokens<'a> {
    access_token: &'a str,
    account_id: Option<&'a str>,
    id_token: Option<&'a str>,
}

impl SignIn {
    fn read(codex_home: &Path) -> Option<Self> {
        let file = codex_home.join("auth.json");
        // Opening it would start a WSL distribution that is stopped.
        let file = path_is_available(&file).then(|| File::open(file).ok())??;
        let size = file.metadata().ok()?.len();
        if size > SIGN_IN_LIMIT {
            return None;
        }
        // With room for all of it, no copy of the sign-in is left behind.
        let mut saved = Zeroizing::new(Vec::with_capacity(size as usize + 1));
        file.take(size + 1).read_to_end(&mut saved).ok()?;
        let Saved { tokens } = serde_json::from_slice(&saved).ok()?;
        let claims = tokens.id_token.and_then(|token| {
            let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
            let mut claims: Value = serde_json::from_slice(&claims).ok()?;
            Some(claims["https://api.openai.com/auth"].take())
        });
        let claims = claims.unwrap_or_default();
        let known = |id: &&str| !id.trim().is_empty();
        let account = tokens
            .account_id
            .filter(known)
            .or_else(|| claims["chatgpt_account_id"].as_str().filter(known))?;
        let token = tokens.access_token.trim();
        // Government accounts have a server of their own.
        (!token.is_empty() && claims["chatgpt_account_is_fedramp"] != true).then(|| Self {
            token: Zeroizing::new(token.to_owned()),
            account: account.trim().to_owned(),
        })
    }

    fn headers(&self) -> Option<HeaderMap> {
        let protocols = Zeroizing::new(format!(
            "codex-app-server, codex-client.desktop, openai-bearer.{}",
            *self.token
        ));
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("sec-websocket-protocol", protocols.as_str()),
            ("chatgpt-account-id", &self.account),
            ("x-openai-product-sku", "codex"),
            ("originator", "token-monitor-rust"),
        ] {
            let mut value = HeaderValue::from_str(value).ok()?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        Some(headers)
    }
}

async fn open(sign_in: &SignIn) -> io::Result<Socket<Upgraded>> {
    let client = crate::outbound::current()
        .client()
        .https_only(true)
        .http1_only()
        .user_agent(concat!("Token Monitor Rust/", env!("CARGO_PKG_VERSION")))
        .build();
    let (Ok(client), Some(headers)) = (client, sign_in.headers()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    connect(&client, SERVER, headers).await
}

/// The task, when it is one that counts here and that Codex doesn't log itself.
fn own_task(thread: &Value, access: &Access) -> Option<Task> {
    let originator = thread["originator"].as_str()?;
    let mut known = WORK.iter().chain([&CLOUD]);
    let source = known.find(|(name, _)| *name == originator)?.1;
    let [environment] = thread["environments"].as_array()?.as_slice() else {
        return None;
    };
    let filled = |value: &Value| {
        value
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let task = Task {
        id: filled(&thread["id"])?,
        model: filled(&thread["model"])?,
        name: filled(&thread["name"]).unwrap_or_default(),
        folder: filled(&environment["cwd"])?,
        environment: filled(&environment["environmentId"])?,
        originator: originator.to_owned(),
    };
    let here = if originator == CLOUD.0 {
        access.started.contains(&task.id)
    } else {
        let folder = &task.folder;
        let absolute = folder.starts_with(['/', '\\']) || Path::new(folder).is_absolute();
        absolute && access.environments.contains(&task.environment)
    };
    let kept = !has_log(thread) && thread["ephemeral"] != true;
    (here && kept && thread["threadSource"] == source).then_some(task)
}

fn has_log(thread: &Value) -> bool {
    thread["path"].as_str().is_some_and(|path| !path.is_empty())
}

#[derive(Debug)]
enum Failure {
    /// The connection is of no more use.
    Lost,
    /// The server refused one request, or didn't answer it.
    Refused,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Lost
    }
}

fn lost(_: Failure) -> Failure {
    Failure::Lost
}

#[derive(Clone, Copy)]
struct Retry {
    attempts: u32,
    at: Instant,
}

type Retries = BTreeMap<String, Retry>;

struct Followed {
    task: Task,
    /// No update came yet since subscribing.
    first: bool,
    resumed: bool,
    /// The task moved elsewhere, or this computer lost it.
    left: bool,
    /// The model that the server chose for a turn instead of the task's own.
    rerouted: Option<(String, String)>,
}

struct Session<'a, S> {
    socket: Socket<S>,
    ledger: &'a mut Ledger,
    retries: &'a mut Retries,
    access: Access,
    followed: BTreeMap<String, Followed>,
    /// Tasks that started while the server's answer to something else was awaited.
    started: Vec<Value>,
    requests: u64,
    /// The server has listed the tasks once.
    connected: bool,
    /// A task that counts here was running in the last list.
    running: bool,
}

impl<'a, S: AsyncRead + AsyncWrite + Unpin> Session<'a, S> {
    fn new(
        socket: Socket<S>,
        ledger: &'a mut Ledger,
        retries: &'a mut Retries,
        access: Access,
    ) -> Self {
        Self {
            socket,
            ledger,
            retries,
            access,
            followed: BTreeMap::new(),
            started: Vec::new(),
            requests: 0,
            connected: false,
            running: false,
        }
    }

    /// Records until the connection is lost, nothing can count any more or the sign-in changed.
    async fn run(
        &mut self,
        mut look: impl FnMut(&Access) -> Option<Access>,
    ) -> Result<(), Failure> {
        let client = json!({"name": "token_monitor_rust", "version": env!("CARGO_PKG_VERSION")});
        let hello = json!({"clientInfo": client, "capabilities": {"experimentalApi": true}});
        self.request("initialize", hello).await.map_err(lost)?;
        self.send(json!({"method": "initialized", "params": {}}))
            .await?;
        while let Some(access) =
            look(&self.access).filter(|access| access.sign_in == self.access.sign_in)
        {
            self.access = access;
            self.discover().await?;
            self.connected = true;
            let mut until = Instant::now() + if self.running { POLL } else { IDLE };
            while let Some(message) = self.message(until).await? {
                self.notice(&message)?;
                for thread in std::mem::take(&mut self.started) {
                    self.follow(&thread).await?;
                    if !self.followed.is_empty() {
                        until = until.min(Instant::now() + POLL);
                    }
                }
            }
        }
        Ok(())
    }

    async fn send(&mut self, message: Value) -> Result<(), Failure> {
        let text = message.to_string();
        Ok(self.socket.send(&text).await?)
    }

    async fn message(&mut self, until: Instant) -> Result<Option<Value>, Failure> {
        while Instant::now() < until {
            let Some(text) = self.socket.receive(until).await? else {
                break;
            };
            if let Ok(message) = serde_json::from_slice(&text) {
                return Ok(Some(message));
            }
        }
        Ok(None)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        self.requests += 1;
        let id = self.requests;
        self.send(json!({"id": id, "method": method, "params": params}))
            .await?;
        let until = Instant::now() + ANSWER;
        while let Some(mut message) = self.message(until).await? {
            if message["id"] == id && message["method"].is_null() {
                return match message.get_mut("result") {
                    Some(result) => Ok(result.take()),
                    None => Err(Failure::Refused),
                };
            }
            self.notice(&message)?;
        }
        Err(Failure::Refused)
    }

    /// Follows the running tasks. The last changed ones come first, so later pages only matter
    /// while a page still has a running task or one that is followed is missing.
    async fn discover(&mut self) -> Result<(), Failure> {
        let mut listed = BTreeSet::new();
        let mut cursors = BTreeSet::new();
        let mut cursor = None;
        self.running = false;
        loop {
            let mut query = json!({
                "archived": false,
                "limit": 100,
                "sortKey": "updated_at",
                "sortDirection": "desc",
                "originators": self.access.originators(),
            });
            if let Some(cursor) = &cursor {
                query["cursor"] = json!(cursor);
            }
            let page = self.request("thread/list", query).await.map_err(lost)?;
            let threads = page["data"].as_array().map_or(&[][..], Vec::as_slice);
            // No update counts any more for a task that left, even while others are looked at.
            for thread in threads {
                if let Some(followed) = thread["id"]
                    .as_str()
                    .and_then(|id| self.followed.get_mut(id))
                {
                    followed.left |= own_task(thread, &self.access).is_none();
                }
            }
            let counts = |thread: &Value| own_task(thread, &self.access).is_some();
            self.running |= threads.iter().any(|row| is_running(row) && counts(row));
            for thread in threads {
                listed.extend(thread["id"].as_str().map(str::to_owned));
                self.follow(thread).await?;
            }
            let running = threads.iter().any(is_running);
            let missing = self.followed.keys().any(|id| !listed.contains(id));
            cursor = page["nextCursor"]
                .as_str()
                .filter(|next| !next.is_empty() && (running || missing))
                .map(str::to_owned);
            match &cursor {
                None => break,
                Some(next) if !cursors.insert(next.clone()) => return Err(Failure::Lost),
                Some(_) => {}
            }
        }
        let missing: Vec<_> = self
            .followed
            .keys()
            .filter(|id| !listed.contains(*id))
            .cloned()
            .collect();
        for id in missing {
            self.unfollow(&id).await?;
        }
        self.retries.retain(|id, _| listed.contains(id));
        Ok(())
    }

    async fn follow(&mut self, thread: &Value) -> Result<(), Failure> {
        let id = thread["id"].as_str().unwrap_or_default();
        if !is_conversation_uuid(id) {
            return Ok(());
        }
        let Some(task) = own_task(thread, &self.access) else {
            if has_log(thread) {
                self.ledger.replaced(id)?;
            }
            return self.unfollow(id).await;
        };
        if let Some(followed) = self.followed.get_mut(id) {
            self.ledger.name(id, &task.name)?;
            followed.task = task;
            if thread["status"]["type"] == "idle" {
                self.ledger.end(id, Utc::now())?;
                if followed.resumed && !followed.left {
                    self.retries.remove(id);
                }
            }
            if followed.left || !is_running(thread) {
                self.unfollow(id).await?;
            }
            return Ok(());
        }
        let retry = self.retries.get(id);
        // Following a task that rests would load it on the server.
        if !is_running(thread) || retry.is_some_and(|retry| Instant::now() < retry.at) {
            return Ok(());
        }
        let attempts = retry.map_or(0, |retry| retry.attempts).min(4);
        let retry = Retry {
            attempts: attempts + 1,
            at: Instant::now() + (RETRY * 2_u32.pow(attempts)).min(wait(300)),
        };
        self.retries.insert(id.to_owned(), retry);
        // The first update can come before the answer.
        let followed = Followed {
            task,
            first: true,
            resumed: false,
            left: false,
            rerouted: None,
        };
        self.followed.insert(id.to_owned(), followed);
        let resume = json!({"threadId": id, "excludeTurns": true});
        match self.request("thread/resume", resume).await {
            Ok(_) => {
                if let Some(followed) = self.followed.get_mut(id) {
                    followed.resumed = true;
                }
                Ok(())
            }
            Err(Failure::Lost) => Err(Failure::Lost),
            // The server can have subscribed all the same.
            Err(Failure::Refused) => {
                self.retries.entry(id.to_owned()).or_insert(retry);
                self.unfollow(id).await
            }
        }
    }

    async fn unfollow(&mut self, id: &str) -> Result<(), Failure> {
        if self.followed.remove(id).is_some() {
            let request = self.request("thread/unsubscribe", json!({"threadId": id}));
            // Closing the connection ends the subscription too.
            request.await.map_err(lost)?;
        }
        Ok(())
    }

    /// Takes what the server tells about a followed task. A question of the server gets no answer.
    fn notice(&mut self, message: &Value) -> Result<(), Failure> {
        let params = &message["params"];
        let method = message["method"].as_str().unwrap_or_default();
        if method == "thread/started" {
            self.started.push(params["thread"].clone());
            return Ok(());
        }
        let id = params["threadId"].as_str().unwrap_or_default();
        let Some(followed) = self.followed.get_mut(id).filter(|task| !task.left) else {
            return Ok(());
        };
        let task = &mut followed.task;
        let turn = params["turnId"].as_str().or(params["turn"]["id"].as_str());
        match method {
            "model/rerouted" => {
                let model = params["toModel"].as_str().map(str::trim);
                if let (Some(turn), Some(model)) = (turn, model.filter(|model| !model.is_empty())) {
                    followed.rerouted = Some((turn.to_owned(), model.to_owned()));
                }
            }
            "thread/tokenUsage/updated" => {
                if let (Some(turn), Some(reading)) = (turn, Reading::read(&params["tokenUsage"])) {
                    let rerouted = followed.rerouted.as_ref().filter(|(at, _)| at == turn);
                    let model = rerouted.map_or(&task.model, |(_, model)| model);
                    let first = std::mem::replace(&mut followed.first, false);
                    if self
                        .ledger
                        .observe(task, model, &reading, first, Utc::now())?
                    {
                        self.retries.remove(id);
                    }
                }
            }
            "turn/completed" => {
                self.retries.remove(id);
                self.ledger.end(id, Utc::now())?;
            }
            "thread/name/updated" => {
                task.name = params["threadName"].as_str().unwrap_or_default().to_owned();
                self.ledger.name(id, &task.name)?;
            }
            "thread/environment/disconnected"
                if params["environmentId"] == task.environment.as_str() =>
            {
                followed.left = true;
                let wait = Instant::now() + RETRY;
                let retry = self.retries.entry(id.to_owned()).or_insert(Retry {
                    attempts: 0,
                    at: wait,
                });
                retry.at = retry.at.max(wait);
            }
            _ => {}
        }
        Ok(())
    }
}

fn is_running(thread: &Value) -> bool {
    thread["status"]["type"] == "active"
}

#[cfg(test)]
mod tests {
    use super::super::socket::tests::Server;
    use super::*;
    use crate::transcripts::Sqlite;
    use tokio::io::DuplexStream;

    const TASK: &str = "01a2b3c4-0000-7000-8000-000000000001";
    const OTHERS: [&str; 5] = [
        "01a2b3c4-0000-7000-8000-000000000002",
        "01a2b3c4-0000-7000-8000-000000000003",
        "01a2b3c4-0000-7000-8000-000000000004",
        "01a2b3c4-0000-7000-8000-000000000005",
        "01a2b3c4-0000-7000-8000-000000000006",
    ];

    fn thread(id: &str, status: &str) -> Value {
        json!({"id": id, "originator": "codex_work_desktop", "threadSource": "user",
            "model": "gpt-generated", "name": "Generated task", "path": null, "ephemeral": false,
            "status": {"type": status},
            "environments": [{"environmentId": "here", "cwd": "/generated"}]})
    }

    fn with(mut thread: Value, field: &str, value: Value) -> Value {
        thread[field] = value;
        thread
    }

    fn access() -> Access {
        Access {
            sign_in: SignIn {
                token: Zeroizing::new("generated".into()),
                account: "generated".into(),
            },
            choice: Choice {
                collect: true,
                ..Choice::default()
            },
            environments: ["here".to_owned()].into(),
            looked: Instant::now(),
            started: BTreeSet::new(),
        }
    }

    fn counts(input: u64, output: u64) -> Value {
        json!({"inputTokens": input, "cachedInputTokens": input / 2, "outputTokens": output,
            "reasoningOutputTokens": output / 2, "totalTokens": input + output})
    }

    fn update(id: &str, turn: &str, total: (u64, u64), last: (u64, u64)) -> Value {
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": id, "turnId": turn,
            "tokenUsage": {"total": counts(total.0, total.1), "last": counts(last.0, last.1),
                "modelContextWindow": 1000}}})
    }

    /// What the server does with a request: what it tells before its answer, the answer, and
    /// what it tells after it. It hangs up when the script ends.
    type Reply = (Vec<Value>, Option<Value>, Vec<Value>);

    /// Runs a session against a server with a script, and returns every message it sent. The
    /// session finds these accesses one after another, and then the last one again.
    async fn talk<const N: usize>(
        ledger: &mut Ledger,
        retries: &mut Retries,
        accesses: [Access; N],
        mut script: impl FnMut(&str, &Value) -> Option<Reply>,
    ) -> Vec<Value> {
        let (near, far): (DuplexStream, _) = tokio::io::duplex(1024 * 1024);
        let first = accesses[0].clone();
        let same = accesses.iter().all(|next| next.sign_in == first.sign_in);
        let mut accesses = accesses.into_iter();
        let look = |last: &Access| accesses.next().or_else(|| Some(last.clone()));
        let observe = async {
            let mut session = Session::new(Socket::new(near), ledger, retries, first);
            session.run(look).await
        };
        let mut server = Server(far);
        let mut sent = Vec::new();
        let serve = async {
            while let Some((_, data)) = server.receive().await {
                let message: Value = serde_json::from_slice(&data).unwrap();
                sent.push(message.clone());
                if message["id"].is_null() {
                    continue;
                }
                let method = message["method"].as_str().unwrap();
                let Some((before, answer, after)) = script(method, &message["params"]) else {
                    break;
                };
                let answer = match answer {
                    Some(result) => json!({"id": message["id"], "result": result}),
                    None => json!({"id": message["id"], "error": {"code": -1}}),
                };
                for message in before.into_iter().chain([answer]).chain(after) {
                    server.send(0x81, message.to_string().as_bytes()).await;
                }
            }
            drop(server);
        };
        let (ended, ()) = tokio::join!(observe, serve);
        assert_eq!(ended.is_err(), same, "only another sign-in ends it early");
        sent
    }

    fn methods(sent: &[Value]) -> Vec<&str> {
        let methods = sent
            .iter()
            .map(|message| message["method"].as_str().unwrap());
        methods.collect()
    }

    fn list(threads: Vec<Value>) -> Option<Reply> {
        Some((
            vec![],
            Some(json!({"data": threads, "nextCursor": null})),
            vec![],
        ))
    }

    fn fine() -> Option<Reply> {
        Some((vec![], Some(json!({})), vec![]))
    }

    #[tokio::test]
    async fn a_running_task_of_this_computer_is_recorded_once() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::fixture(temp.path());
        let mut ledger = Ledger::open(&config);
        let mut lists = 0;
        let mut resumed = 0;
        let elsewhere = json!([{"environmentId": "there", "cwd": "/generated"}]);
        let two = json!([{"environmentId": "here", "cwd": "/a"},
            {"environmentId": "here", "cwd": "/b"}]);
        let others = [
            with(thread(OTHERS[0], "active"), "environments", elsewhere),
            with(thread(OTHERS[1], "active"), "environments", two),
            with(thread(OTHERS[2], "active"), "path", json!("rollout.jsonl")),
            with(
                thread(OTHERS[3], "active"),
                "originator",
                json!("codex_cloud"),
            ),
            thread(OTHERS[4], "idle"),
        ];
        let sent = talk(&mut ledger, &mut Retries::new(), [access()], |method, params| {
            match method {
                "initialize" | "thread/unsubscribe" => fine(),
                "thread/list" => {
                    let work = WORK.map(|(originator, _)| originator);
                    assert_eq!(params["originators"], json!(work));
                    lists += 1;
                    let mine = match lists {
                        1 | 3 => thread(TASK, "active"),
                        2 => thread(TASK, "idle"),
                        4 => with(thread(TASK, "active"), "path", json!("rollout.jsonl")),
                        _ => return None,
                    };
                    list(others.iter().cloned().chain([mine]).collect())
                }
                "thread/resume" => {
                    assert_eq!(*params, json!({"threadId": TASK, "excludeTurns": true}));
                    resumed += 1;
                    if resumed == 2 {
                        // What happened while nobody looked can't be told apart, so it is left out.
                        let first = update(TASK, "3", (500, 100), (100, 10));
                        return Some((
                            vec![first],
                            Some(json!({})),
                            vec![update(TASK, "3", (520, 110), (20, 10))],
                        ));
                    }
                    let before = vec![update(TASK, "1", (100, 20), (40, 10))];
                    let after = vec![
                        json!({"id": 1, "method": "item/approval", "params": {"threadId": TASK}}),
                        update(TASK, "1", (150, 30), (50, 10)),
                        update(TASK, "1", (150, 30), (50, 10)),
                        update(TASK, "1", (100, 20), (40, 10)),
                        update(OTHERS[0], "1", (150, 30), (50, 10)),
                        // One request, told in two parts.
                        update(TASK, "1", (160, 34), (60, 14)),
                        json!({"method": "model/rerouted", "params": {"threadId": TASK,
                            "turnId": "2", "toModel": "gpt-other"}}),
                        update(TASK, "2", (180, 40), (20, 6)),
                        json!({"method": "thread/name/updated", "params": {"threadId": TASK,
                            "threadName": "Renamed task"}}),
                    ];
                    Some((before, Some(json!({})), after))
                }
                _ => panic!("{method} was sent"),
            }
        })
        .await;
        assert_eq!(
            methods(&sent),
            [
                "initialize",
                "initialized",
                "thread/list",
                "thread/resume",
                "thread/list",
                "thread/unsubscribe",
                "thread/list",
                "thread/resume",
                "thread/list",
                "thread/unsubscribe",
                "thread/list"
            ]
        );
        let folder = folder(&config).join("sessions");
        let files: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        // Codex logs the task itself by now.
        let log = folder.join(format!("work-{TASK}.replaced"));
        let rows: Vec<Value> = fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let of = |kind: &str| -> Vec<&Value> {
            let rows = rows.iter().map(|row| &row["payload"]);
            rows.filter(|payload| payload["type"] == kind).collect()
        };
        let used = |name: &str| -> Vec<(u64, u64)> {
            let counts = of("token_count").into_iter().map(|row| &row["info"][name]);
            let count = |row: &Value, name: &str| row[name].as_u64().unwrap();
            counts
                .map(|row| (count(row, "input_tokens"), count(row, "output_tokens")))
                .collect()
        };
        assert_eq!(
            used("last_token_usage"),
            [(50, 10), (10, 4), (20, 6), (20, 10)]
        );
        assert_eq!(
            used("total_token_usage"),
            [(50, 10), (60, 14), (80, 20), (100, 30)]
        );
        let models: Vec<_> = rows
            .iter()
            .filter(|row| row["type"] == "turn_context")
            .map(|row| row["payload"]["model"].as_str().unwrap())
            .collect();
        assert_eq!(
            models,
            [
                "gpt-generated",
                "gpt-generated",
                "gpt-other",
                "gpt-generated"
            ]
        );
        assert_eq!(
            (of("task_started").len(), of("task_complete").len()),
            (2, 1)
        );
        assert_eq!(
            super::super::names(&folder.join(".."))[TASK],
            "Generated task"
        );
    }

    #[tokio::test]
    async fn a_task_that_cannot_be_followed_is_left_alone_for_a_while() {
        let temp = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(&Config::fixture(temp.path()));
        let mut retries = Retries::new();
        for connection in 0..2 {
            let mut lists = 0;
            let sent = talk(
                &mut ledger,
                &mut retries,
                [access()],
                |method, _| match method {
                    "thread/list" => {
                        lists += 1;
                        (lists < 3).then(|| list(vec![thread(TASK, "active")]))?
                    }
                    "thread/resume" => Some((vec![], None, vec![])),
                    _ => fine(),
                },
            )
            .await;
            let tries = methods(&sent).into_iter();
            let tries = tries.filter(|method| *method == "thread/resume").count();
            assert_eq!(tries, 1 - connection, "a new connection keeps the wait");
            // The short waits of the tests can end before a slow computer connects again.
            retries.get_mut(TASK).unwrap().at += Duration::from_secs(60);
        }
    }

    #[tokio::test]
    async fn a_task_that_leaves_this_computer_stops_counting() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::fixture(temp.path());
        let mut ledger = Ledger::open(&config);
        let mut lists = 0;
        let sent = talk(
            &mut ledger,
            &mut Retries::new(),
            [access()],
            |method, _| match method {
                "thread/list" => {
                    lists += 1;
                    (lists < 3).then(|| list(vec![thread(TASK, "active")]))?
                }
                "thread/resume" => Some((
                    vec![update(TASK, "1", (100, 20), (40, 10))],
                    Some(json!({})),
                    vec![
                        json!({"method": "thread/environment/disconnected",
                        "params": {"threadId": TASK, "environmentId": "here"}}),
                        update(TASK, "1", (150, 30), (50, 10)),
                    ],
                )),
                _ => fine(),
            },
        )
        .await;
        let ends = [
            "thread/resume",
            "thread/list",
            "thread/unsubscribe",
            "thread/list",
        ];
        assert_eq!(methods(&sent)[3..], ends);
        assert!(!folder(&config).join("sessions").exists());
    }

    #[tokio::test]
    async fn a_cloud_task_counts_only_where_it_was_started() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::fixture(temp.path());
        let mut ledger = Ledger::open(&config);
        let mut access = access();
        access.environments.clear();
        access.choice.collect = false;
        access.choice.cloud = true;
        access.started = [TASK, OTHERS[1]].map(str::to_owned).into();
        let place = json!([{"environmentId": "cloud", "cwd": "/workspace/generated"}]);
        let cloud = |id| {
            let thread = with(thread(id, "active"), "originator", json!("codex_cloud"));
            with(thread, "environments", place.clone())
        };
        let mut lists = 0;
        let sent = talk(
            &mut ledger,
            &mut Retries::new(),
            [access],
            |method, params| match method {
                "thread/list" => {
                    assert_eq!(params["originators"], json!(["codex_cloud"]));
                    lists += 1;
                    let work = thread(OTHERS[1], "active");
                    (lists < 2).then(|| list(vec![cloud(OTHERS[0]), work, cloud(TASK)]))?
                }
                "thread/resume" => Some((
                    vec![update(TASK, "1", (100, 20), (40, 10))],
                    Some(json!({})),
                    vec![update(TASK, "1", (150, 30), (50, 10))],
                )),
                _ => fine(),
            },
        )
        .await;
        let resumed: Vec<_> = sent
            .iter()
            .filter(|message| message["method"] == "thread/resume")
            .map(|message| message["params"]["threadId"].as_str().unwrap())
            .collect();
        assert_eq!(resumed, [TASK]);
        let session = format!("work-{TASK}");
        assert_eq!(super::super::counted(&config), [session].into());
    }

    #[tokio::test]
    async fn nothing_is_listed_again_soon_while_no_task_runs() {
        let temp = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(&Config::fixture(temp.path()));
        for (status, soon) in [("active", true), ("idle", false)] {
            let mut lists: Vec<Instant> = Vec::new();
            talk(&mut ledger, &mut Retries::new(), [access()], |method, _| {
                if method == "thread/list" {
                    lists.push(Instant::now());
                    if lists.len() > 2 {
                        return None;
                    }
                    return list(vec![thread(TASK, status)]);
                }
                fine()
            })
            .await;
            assert_eq!(lists[1] - lists[0] < IDLE, soon, "{status}");
        }
        // A task that starts is followed at once, and then looked at again soon.
        let mut lists: Vec<Instant> = Vec::new();
        let sent = talk(&mut ledger, &mut Retries::new(), [access()], |method, _| {
            if method == "thread/list" {
                lists.push(Instant::now());
                return match lists.len() {
                    1 => {
                        let started = json!({"method": "thread/started",
                            "params": {"thread": thread(TASK, "active")}});
                        let empty = json!({"data": [], "nextCursor": null});
                        Some((vec![], Some(empty), vec![started]))
                    }
                    2 => list(vec![thread(TASK, "active")]),
                    _ => None,
                };
            }
            fine()
        })
        .await;
        assert_eq!(methods(&sent)[3], "thread/resume");
        assert!(lists[1] - lists[0] < IDLE);
    }

    #[tokio::test]
    async fn a_refused_list_waits_longer_each_time() {
        let temp = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(&Config::fixture(temp.path()));
        for refused in [true, false] {
            let (near, far): (DuplexStream, _) = tokio::io::duplex(1024 * 1024);
            let (mut retries, mut server) = (Retries::new(), Server(far));
            let observe = async {
                let socket = Socket::new(near);
                let mut session = Session::new(socket, &mut ledger, &mut retries, access());
                let ended = session.run(|last| Some(last.clone())).await;
                (ended, session.connected)
            };
            let serve = async {
                let mut lists = 0;
                while let Some((_, data)) = server.receive().await {
                    let message: Value = serde_json::from_slice(&data).unwrap();
                    let list = message["method"] == "thread/list";
                    lists += usize::from(list);
                    if lists > 1 {
                        break;
                    }
                    let mut answer = json!({"id": message["id"], "result": {"data": []}});
                    if refused && list {
                        answer = json!({"id": message["id"], "error": {"code": -1}});
                    }
                    if !message["id"].is_null() {
                        server.send(0x81, answer.to_string().as_bytes()).await;
                    }
                }
                drop(server);
            };
            let ((ended, connected), ()) = tokio::join!(observe, serve);
            assert!(ended.is_err());
            assert_eq!(connected, !refused, "it is a failed connection");
        }
    }

    #[tokio::test]
    async fn a_refused_sign_in_is_not_sent_again_until_its_file_changes() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(temp.path());
        config.codex_work.cloud = true;
        fs::create_dir_all(&config.codex_home).unwrap();
        let sign_in = |token: &str| {
            let saved = json!({"tokens": {"access_token": token, "account_id": "one"}});
            fs::write(config.codex_home.join("auth.json"), saved.to_string()).unwrap();
        };
        sign_in("first");
        let row = format!(
            "INSERT INTO settings VALUES ('thread-client-id-v1:local%3A{TASK}', '\"client-new-thread:generated\"')"
        );
        let started = Started::new(&config.codex_home).file;
        let table = "CREATE TABLE settings (key TEXT, value TEXT)";
        crate::transcripts::write_fixture(&started, &[table, &row]);
        let sent = std::cell::RefCell::new(Vec::new());
        let open = async |own: &SignIn| -> io::Result<Socket<DuplexStream>> {
            sent.borrow_mut().push(own.token.to_string());
            Err(io::ErrorKind::PermissionDenied.into())
        };
        let look = async {
            sleep(IDLE * 4).await;
            assert_eq!(*sent.borrow(), ["first"]);
            sign_in("second one");
            sleep(IDLE * 4).await;
        };
        tokio::select! {
            () = observe(&config, open) => {}
            () = look => {}
        }
        assert_eq!(*sent.borrow(), ["first", "second one"]);
    }

    #[test]
    fn a_sign_in_file_without_an_end_is_not_read() {
        let temp = tempfile::tempdir().unwrap();
        let mut saved = json!({"tokens": {"access_token": "generated", "account_id": "one"}});
        let file = temp.path().join("auth.json");
        fs::write(&file, saved.to_string()).unwrap();
        assert!(SignIn::read(temp.path()).is_some());
        saved["padding"] = json!("a".repeat(2 * 1024 * 1024));
        fs::write(&file, saved.to_string()).unwrap();
        assert!(SignIn::read(temp.path()).is_none());
    }

    #[tokio::test]
    async fn a_change_on_this_computer_keeps_the_connection() {
        let temp = tempfile::tempdir().unwrap();
        let mut ledger = Ledger::open(&Config::fixture(temp.path()));
        let mut empty = access();
        empty.environments.clear();
        let mut other = access();
        other.sign_in.account = "other".into();
        let mut lists = 0;
        let script = |method: &str, _: &Value| match method {
            "thread/list" => {
                lists += 1;
                (lists < 3).then(|| list(vec![thread(TASK, "active")]))?
            }
            _ => fine(),
        };
        let accesses = [access(), empty, other];
        let sent = talk(&mut ledger, &mut Retries::new(), accesses, script).await;
        let ends = [
            "thread/list",
            "thread/resume",
            "thread/list",
            "thread/unsubscribe",
        ];
        assert_eq!(methods(&sent)[2..], ends);
    }

    #[test]
    fn chatgpt_knows_which_tasks_were_started_here() {
        let temp = tempfile::tempdir().unwrap();
        let mut started = Started::new(temp.path());
        assert!(started.read().is_empty());
        let row = |key: &str, value: &str| {
            format!("INSERT INTO settings VALUES ('thread-client-id-v1:{key}', '{value}')")
        };
        let new = r#""client-new-thread:generated""#;
        let rows = [
            "CREATE TABLE settings (key TEXT, value TEXT)".to_owned(),
            row(&format!("local%3A{TASK}"), new),
            row(&format!("local:{}", OTHERS[0]), new),
            row(&format!("remote%3A{}", OTHERS[1]), new),
            row(&format!("local%3A{}", OTHERS[2]), r#""opened""#),
            row(
                &format!("local%3A{}", OTHERS[3]),
                "client-new-thread:generated",
            ),
            format!(
                "INSERT INTO settings VALUES ('other:local%3A{}', '{new}')",
                OTHERS[4]
            ),
        ];
        let rows: Vec<_> = rows.iter().map(String::as_str).collect();
        crate::transcripts::write_fixture(&started.file, &rows);
        let two: BTreeSet<_> = [TASK, OTHERS[0]].map(str::to_owned).into();
        assert_eq!(started.read(), &two);
        // While ChatGPT writes, the last answer stays.
        let delete = "DELETE FROM settings WHERE key LIKE '%:local:%'";
        crate::transcripts::write_fixture(&started.file, &[delete]);
        started.stamp = None;
        let writing = Sqlite::open(&started.file, 2);
        writing.run("BEGIN EXCLUSIVE");
        assert_eq!(started.read(), &two);
        drop(writing);
        assert_eq!(started.read(), &[TASK.to_owned()].into());
        // Anything else that can't be read says nothing about this computer.
        crate::transcripts::write_fixture(&started.file, &["DROP TABLE settings"]);
        started.stamp = None;
        assert!(started.read().is_empty());
    }

    #[test]
    fn the_sign_in_of_codex_is_read_and_goes_into_no_other_header() {
        let temp = tempfile::tempdir().unwrap();
        let read = |tokens: Value| {
            let saved = json!({"OPENAI_API_KEY": "other", "tokens": tokens}).to_string();
            fs::write(temp.path().join("auth.json"), saved).unwrap();
            SignIn::read(temp.path())
        };
        let id = |claims: Value| {
            let claims = json!({"https://api.openai.com/auth": claims}).to_string();
            format!("e30.{}.e30", URL_SAFE_NO_PAD.encode(claims))
        };
        assert!(SignIn::read(temp.path()).is_none());
        let own = json!({"access_token": "generated-token", "account_id": "one"});
        let headers = read(own).unwrap().headers().unwrap();
        for (name, value) in &headers {
            let holds = value.to_str().unwrap().contains("generated-token");
            assert_eq!(holds, name == "sec-websocket-protocol");
            assert!(value.is_sensitive());
        }
        assert_eq!(headers["chatgpt-account-id"], "one");
        let claimed = id(json!({"chatgpt_account_id": "two"}));
        let claimed = read(json!({"access_token": "generated-token", "id_token": claimed}));
        assert_eq!(claimed.unwrap().account, "two");
        let government = id(json!({"chatgpt_account_is_fedramp": true}));
        for refused in [
            json!({"access_token": "a", "account_id": "one", "id_token": government}),
            json!({"access_token": " ", "account_id": "one"}),
            json!({"access_token": "a"}),
            json!(null),
        ] {
            assert!(read(refused).is_none());
        }
    }

    #[test]
    fn the_processes_are_not_listed_again_right_away() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(temp.path());
        config.codex_work.collect = true;
        let mut started = Started::new(&config.codex_home);
        let mut before = access();
        assert!(Access::read(&config, &mut started, Some(&before)).is_none());
        fs::create_dir_all(&config.codex_home).unwrap();
        let saved = r#"{"tokens":{"access_token":"generated","account_id":"generated"}}"#;
        fs::write(config.codex_home.join("auth.json"), saved).unwrap();
        let mut runs_here = |before: &Access| {
            let access = Access::read(&config, &mut started, Some(before));
            access.is_some_and(|access| access.environments.contains("here"))
        };
        assert!(runs_here(&before));
        before.looked = Instant::now().checked_sub(IDLE).unwrap();
        assert!(!runs_here(&before));
    }

    #[test]
    fn nothing_is_observed_until_it_is_turned_on_and_only_one_copy_observes() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(temp.path());
        assert!(Observer::start(&config).is_none());
        assert!(!folder(&config).exists());
        config.codex_work.collect = true;
        config.codex_work.cloud = true;
        config.untracked.insert(Tool::Codex);
        assert!(Observer::start(&config).is_none());
        let first = lock(&config).unwrap();
        assert!(lock(&config).is_err());
        drop(first);
        assert!(lock(&config).is_ok());
    }
}

mod agent_view;
mod dashboard;
mod draw;
mod hub_view;
pub(crate) mod limits;
mod picker;
mod prices;
pub(crate) mod scan;
mod screen;
mod settings;
mod setup;
mod status;
mod summary;
mod term;
mod texts;
mod words;

use crate::hub::{self, DEFAULT_BIND, SECRET_ENV};
use crate::hub_endpoint::{Endpoint, read_json};
use crate::language::Language;
use crate::output::{log, say, warn};
use crate::profile_json;
use crate::scanner_report::{ScannerClient, Tool};
use crate::standalone;
use crate::this_computer;
use axum::body::Bytes;
use chrono::{Local, NaiveDate};
use limits::Limits;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use settings::{Role, Settings, environment_secret};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use texts::Text;
use tokio::sync::oneshot;

const HELP: &str = "Usage: token-monitor-agent [command]

Without a command, the agent starts what setup saved. The first time, it opens setup in a terminal.
Without a terminal and with the secret in the environment, it ignores what setup saved. Use run there.

  setup [--plain]        Choose what this computer does: agent, Hub or both.
                         With --plain it asks for numbers, for example for a screen reader.
  status | doctor        Check the saved setup, the scanner and the Hub
  run                    Start with plain output, as for a service
  agent | hub | both     Start another role this time
  once                   Send the usage one time
  preview                Print what would be sent
  version                Print the version (also --version or -v)

With options, the agent uses only these and nothing from setup:

  token-monitor-agent [--hub <URL>] [--scanner <path>] [--state-dir <directory>] [--clients <comma-separated IDs>] [--name <device name>] [--interval <seconds>] [--system] [--share-lifetime-history | --no-history] [--watch] [--wsl] [--sessions] [--projects] [--session-archive] [--once | --dry-run]";

struct Options {
    hub: String,
    secret: String,
    scanner: PathBuf,
    state: PathBuf,
    clients: Vec<ScannerClient>,
    /// The tools whose limits go along.
    limits: Vec<&'static str>,
    /// Whether they have what was spent from balances.
    limits_spend: bool,
    /// Whether the Hub hears how busy this computer is.
    system: bool,
    share_lifetime_history: bool,
    history: bool,
    #[cfg_attr(not(desktop), allow(dead_code))]
    watch: bool,
    #[cfg(windows)]
    scan_wsl: bool,
    sessions: bool,
    projects: bool,
    #[cfg(windows)]
    session_archive: bool,
    name: String,
    interval: Duration,
    once: bool,
    dry_run: bool,
}

/// Whether the environment asks to share how busy this computer is, as for the agent of Javis.
fn environment_system() -> bool {
    std::env::var("TOKEN_MONITOR_SYSTEM").is_ok_and(|on| on == "1")
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> io::Result<Option<Self>> {
        let mut options = Self {
            hub: format!("http://{DEFAULT_BIND}"),
            secret: environment_secret().unwrap_or_default(),
            scanner: PathBuf::from("tokscale"),
            state: PathBuf::from("agent-data"),
            clients: parse_clients("codex,claude")?,
            limits: Vec::new(),
            limits_spend: false,
            system: environment_system(),
            share_lifetime_history: false,
            history: true,
            watch: false,
            #[cfg(windows)]
            scan_wsl: false,
            sessions: false,
            projects: false,
            #[cfg(windows)]
            session_archive: false,
            name: "Token Monitor Agent".to_owned(),
            interval: Duration::from_secs(300),
            once: false,
            dry_run: false,
        };
        while let Some(arg) = args.next() {
            let mut next = || {
                args.next()
                    .filter(|value| {
                        !value.is_empty() && !value.as_encoded_bytes().starts_with(b"-")
                    })
                    .ok_or_else(|| invalid("An agent option is missing its value."))
            };
            match arg.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--hub") => options.hub = text(next()?)?,
                Some("--scanner") => options.scanner = next()?.into(),
                Some("--state-dir") => options.state = next()?.into(),
                Some("--clients") => options.clients = parse_clients(&text(next()?)?)?,
                Some("--name") => options.name = valid_name(&text(next()?)?)?,
                Some("--interval") => {
                    let seconds = text(next()?)?
                        .parse()
                        .ok()
                        .filter(|seconds| (1..=1800).contains(seconds))
                        .ok_or_else(|| invalid("Choose an interval from 1 to 1800 seconds."))?;
                    options.interval = Duration::from_secs(seconds);
                }
                Some("--once") => options.once = true,
                Some("--system") => options.system = true,
                Some("--share-lifetime-history") => options.share_lifetime_history = true,
                Some("--no-history") => options.history = false,
                Some("--watch") if cfg!(desktop) => options.watch = true,
                Some("--watch") => return Err(invalid("The file watcher needs a desktop build.")),
                #[cfg(windows)]
                Some("--wsl") => options.scan_wsl = true,
                #[cfg(not(windows))]
                Some("--wsl") => return Err(invalid("WSL collection is available on Windows.")),
                Some("--sessions") => options.sessions = true,
                Some("--projects") => options.projects = true,
                #[cfg(windows)]
                Some("--session-archive") => options.session_archive = true,
                #[cfg(not(windows))]
                Some("--session-archive") => {
                    return Err(invalid(
                        "The agent's session archive is available on Windows.",
                    ));
                }
                Some("--dry-run") => options.dry_run = true,
                _ => {
                    return Err(invalid(
                        "Unknown agent option. Use --help for the supported options.",
                    ));
                }
            }
        }
        if !options.history && options.share_lifetime_history {
            return Err(invalid(
                "Choose either --share-lifetime-history or --no-history.",
            ));
        }
        Ok(Some(options))
    }
}

fn parse_clients(value: &str) -> io::Result<Vec<ScannerClient>> {
    let mut clients = Vec::new();
    for id in value.split(',') {
        let deserializer =
            serde::de::value::StrDeserializer::<serde::de::value::Error>::new(id.trim());
        let mut client = ScannerClient::deserialize(deserializer)
            .map_err(|_| invalid("Use supported Tokscale client IDs."))?;
        if client.id == client.tool.id() {
            client.id = client.tool.scanner_id();
        }
        if !clients.contains(&client) {
            clients.push(client);
        }
    }
    Ok(clients)
}

fn valid_name(name: &str) -> io::Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err(invalid("Choose a device name from 1 to 120 characters."));
    }
    Ok(name.to_owned())
}

fn text(value: OsString) -> io::Result<String> {
    value
        .into_string()
        .map_err(|_| invalid("This agent option requires UTF-8 text."))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// How long the agent waits after a Hub didn't remove the earlier ID.
const RETIRE: Duration = Duration::from_secs(600);

/// What every version of the agent reads. It can only have random IDs.
const IDENTITY: &str = "identity.json";
/// The same with an ID from the settings of the app.
const CHOSEN: &str = "identity-chosen.json";

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    id: Option<String>,
    /// The ID it had before it took over the one of the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    earlier: Option<String>,
    /// The Hub that can still have the usage under the earlier ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hub: Option<String>,
    /// When that Hub last didn't remove it.
    #[serde(skip)]
    failed: Option<Instant>,
}

impl Identity {
    /// Has the ID that the app on this computer uses too, or else the one from this state directory.
    fn open(root: &Path, shared: Option<&Path>, hub: &str) -> io::Result<Self> {
        let every = profile_json::read::<Self>(&root.join(IDENTITY))?;
        let chosen = profile_json::read::<Self>(&root.join(CHOSEN))?;
        let mut identity = if chosen.id.is_some() { chosen } else { every };
        let id = shared
            .and_then(this_computer::device)
            .or_else(|| identity.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if identity.id.as_ref() != Some(&id) {
            if let Some(own) = identity.id.replace(id.clone()) {
                identity.earlier = Some(own);
                identity.hub = Some(hub.to_owned());
            }
            identity.save(root)?;
        }
        if let Some(folder) = shared {
            // Without that folder the agent still has its own copy.
            let _ = this_computer::set_device(folder, &id);
        }
        // The file keeps it until the agent sends to that Hub again.
        identity.earlier = identity
            .earlier
            .filter(|_| identity.hub.as_deref() == Some(hub));
        // An earlier version sends under the random ID, and may have done so in the meantime.
        if identity.earlier.is_none() && !this_computer::random_id(&id) {
            identity.earlier = shared.and_then(this_computer::random);
        }
        Ok(identity)
    }

    fn save(&self, root: &Path) -> io::Result<()> {
        let path = root.join(CHOSEN);
        let random = |id: &String| this_computer::random_id(id);
        let every = root.join(IDENTITY);
        if [&self.id, &self.earlier].into_iter().flatten().all(random) {
            profile_json::write(&every, self)?;
            return match std::fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let mut old = profile_json::read::<Self>(&every)?;
        old.id = (self.id.clone().filter(random))
            .or(old.id.filter(random))
            .or_else(|| Some(uuid::Uuid::new_v4().to_string()));
        old.earlier = self.earlier.clone().filter(random);
        old.hub = self.hub.clone().filter(|_| old.earlier.is_some());
        profile_json::write(&every, &old)?;
        profile_json::write(&path, self)
    }

    /// Takes the usage under the earlier ID off the Hub once, because it would count twice.
    async fn retire(&mut self, root: &Path, client: &reqwest::Client, endpoint: &Endpoint) {
        let waits = self.failed.is_some_and(|at| at.elapsed() < RETIRE);
        let Some(earlier) = self.earlier.as_deref().filter(|_| !waits) else {
            return;
        };
        let device = endpoint.resource(&["devices", earlier]);
        let request = client.delete(device);
        let request = request.header(AUTHORIZATION, endpoint.authorization.clone());
        let status = request.send().await.map(|response| response.status());
        let gone = [reqwest::StatusCode::OK, reqwest::StatusCode::NOT_FOUND];
        if status.is_ok_and(|status| gone.contains(&status)) {
            (self.earlier, self.hub) = (None, None);
            // After a failure, the next start asks once more, and the Hub knows nothing of it.
            let _ = self.save(root);
        } else {
            self.failed = Some(Instant::now());
        }
    }
}

/// Makes sure that no other program on this computer sends the same usage to this Hub.
fn claim_usage(
    folder: Option<&Path>,
    hub: &str,
) -> io::Result<Option<profile_json::DirectoryLock>> {
    let claim = |folder| {
        // A program that only looks is done soon, also on a busy computer.
        for _ in 0..20 {
            match this_computer::claim(folder, hub) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                claimed => return claimed,
            }
        }
        this_computer::claim(folder, hub)
    };
    match folder.map(claim).transpose() {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "Token Monitor already sends the usage of this computer to this Hub. Quit the app or the other agent first.",
        )),
        claimed => Ok(claimed.unwrap_or_else(|_| unchecked())),
    }
}

/// Without the lock nothing can be agreed, and the agent sends all the same.
fn unchecked() -> Option<profile_json::DirectoryLock> {
    warn("Could not check whether another program sends the usage of this computer.");
    None
}

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Command {
    /// The role that setup saved, or another one this time.
    Start {
        role: Option<Role>,
        plain: bool,
    },
    Setup {
        plain: bool,
    },
    Status,
    Once,
    Preview,
    /// Options alone say everything, and nothing saved counts.
    Options,
}

impl Command {
    fn parse(args: &[OsString]) -> io::Result<Self> {
        let unknown = || invalid("Unknown agent command. Use --help for the supported ones.");
        let Some(first) = args.first() else {
            return Ok(Self::Start {
                role: None,
                plain: false,
            });
        };
        let first = first.to_str().ok_or_else(unknown)?;
        if first.starts_with('-') {
            return Ok(Self::Options);
        }
        if first == "setup" && args.len() == 2 && args[1] == "--plain" {
            return Ok(Self::Setup { plain: true });
        }
        let second = args.get(1).map(|role| {
            let role = role.to_str().and_then(Role::named);
            role.filter(|_| first == "run" && args.len() == 2)
                .ok_or_else(unknown)
        });
        let second = second.transpose()?;
        Ok(match first {
            "run" => Self::Start {
                role: second,
                plain: true,
            },
            "setup" => Self::Setup { plain: false },
            "status" | "doctor" => Self::Status,
            "once" => Self::Once,
            "preview" => Self::Preview,
            role => Self::Start {
                role: Some(Role::named(role).ok_or_else(unknown)?),
                plain: false,
            },
        })
    }
}

impl Command {
    /// Before there was a setup, a service started without arguments and with the secret in its
    /// environment. It goes on in the same way, whatever setup saved.
    fn is_older_service(&self, secret: bool, interactive: bool) -> bool {
        let bare = Self::Start {
            role: None,
            plain: false,
        };
        *self == bare && secret && !interactive
    }
}

pub(crate) fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [only] = &args[..]
        && ["version", "--version", "-v"]
            .iter()
            .any(|name| only == name)
    {
        return crate::output::say(env!("CARGO_PKG_VERSION"));
    }
    let command = Command::parse(&args)?;
    let environment = environment_secret();
    if command.is_older_service(environment.is_some(), term::interactive()) {
        return start_with(args.into_iter());
    }
    let (role, plain) = match command {
        Command::Options => return start_with(args.into_iter()),
        Command::Setup { plain } => return set_up(&settings::folder()?, plain).map(|_| ()),
        Command::Status => return status::run(&settings::folder()?),
        Command::Once => return start_once(false),
        Command::Preview => return start_once(true),
        Command::Start { role, plain } => (role, plain),
    };
    let folder = settings::folder()?;
    let mut saved = Settings::open(&folder)?;
    if role.is_none() && saved.newer_role {
        saved.chosen()?;
    }
    if saved.role.is_none() && role.is_none() {
        // This is how an agent started before there was a setup.
        if environment.is_some() && !plain {
            return start_with(args.into_iter());
        }
        if plain || !term::interactive() {
            return Err(invalid(
                "Choose a role first with token-monitor-agent setup, or use the options of --help.",
            ));
        }
        if !set_up(&folder, false)? {
            return Ok(());
        }
        saved = Settings::open(&folder)?;
    }
    let role = role.or(saved.role).unwrap_or(Role::Agent);
    note_environment(&saved, role, environment.as_deref());
    let environment = environment.as_deref();
    let server = role
        .serves()
        .then(|| saved.server(&folder, environment))
        .transpose()?;
    let sender = role
        .sends()
        .then(|| saved.sender(&folder, role, environment))
        .transpose()?;
    let dashboard = (!plain && term::interactive()).then_some(saved.language);
    start(sender, server, dashboard)
}

fn note_environment(saved: &Settings, role: Role, environment: Option<&str>) {
    let own = if role.serves() {
        &saved.own_secret
    } else {
        &saved.secret
    };
    if environment.is_some() && own.is_some() {
        warn(format_args!(
            "The secret in {SECRET_ENV} is used instead of the saved one."
        ));
    }
}

fn set_up(folder: &Path, plain: bool) -> io::Result<bool> {
    if !term::interactive() {
        let settings = Settings::default();
        return Err(settings.problem(Text::NeedsTerminal));
    }
    let check = |hub: &str, secret: &str| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        runtime
            .map_err(|_| Text::HubFailed)?
            .block_on(status::reach(hub, secret))
    };
    let computer = setup::Computer {
        name: setup::computer_name(),
        scanner: beside_this_program().unwrap_or_else(|| PathBuf::from("tokscale")),
        limits: limits::offered(),
        address: setup::private_address(),
        sent_elsewhere: &status::sent_now,
        check: &check,
    };
    let _ending = restore_when_ended();
    let plain = plain || term::is_read_aloud();
    setup::run(&mut setup::Terminal { plain }, folder, &computer)
}

/// While a secret is typed the terminal shows nothing. Gives it back also when the system ends
/// setup. Dropping the result stops this.
fn restore_when_ended() -> oneshot::Sender<()> {
    let (setup, done) = oneshot::channel();
    // Without the thread, setup works all the same.
    let _ = std::thread::Builder::new().spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let ended = runtime.block_on(async {
            let shutdown = standalone::Shutdown::new(true)?;
            tokio::select! {
                result = shutdown.requested() => result.map(|()| true),
                _ = done => Ok(false),
            }
        })?;
        if ended {
            term::leave();
            std::process::exit(1);
        }
        Ok::<_, io::Error>(())
    });
    setup
}

fn beside_this_program() -> Option<PathBuf> {
    let name = format!("tokscale{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::current_exe().ok()?.with_file_name(name);
    path.is_file().then_some(path)
}

/// Sends the usage once with the saved setup, or only prints it.
fn start_once(preview: bool) -> io::Result<()> {
    let folder = settings::folder()?;
    let saved = Settings::open(&folder)?;
    let options = match saved.chosen()? {
        Role::Hub => {
            return Err(invalid(
                "This computer is a Hub and reads no usage itself. Setup can change that.",
            ));
        }
        _ if preview => saved.collector(&folder)?,
        Role::Both => {
            return Err(invalid(
                "This computer sends its usage to its own Hub, which only runs with token-monitor-agent run.",
            ));
        }
        Role::Agent => {
            let environment = environment_secret();
            note_environment(&saved, Role::Agent, environment.as_deref());
            saved.sender(&folder, Role::Agent, environment.as_deref())?
        }
    };
    let options = Options {
        once: true,
        dry_run: preview,
        ..options
    };
    start(Some(options), None, None)
}

fn start_with(args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let Some(options) = Options::parse(args)? else {
        return say(format_args!(
            "{HELP}\nSet {SECRET_ENV} before uploading usage."
        ));
    };
    start(Some(options), None, None)
}

/// `dashboard` is the language for one, or nothing for plain lines.
fn start(
    sender: Option<Options>,
    server: Option<standalone::Start>,
    dashboard: Option<Language>,
) -> io::Result<()> {
    let _hub_lock = server.as_ref().map(standalone::Start::lock).transpose()?;
    let sender = sender
        .map(|options| Sender::open(options, server.is_some()))
        .transpose()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        // Before the terminal changes, so that nothing can end the program in between.
        let shutdown = standalone::Shutdown::new(dashboard.is_some())?;
        // The Hub listens before the agent has anything to send to it.
        let server = server.map(standalone::Start::open).transpose()?;
        let address = server.as_ref().map(hub::Server::address).transpose()?;
        // An old console without escape sequences gets lines too.
        let raw = dashboard.and_then(|language| Some((language, term::Raw::screen().ok()?)));
        let (dashboard, raw) = match raw {
            Some((language, raw)) => {
                let local = sender.as_ref().map(|sender| sender.device.clone());
                let own = address.map(|address| (address.to_string(), local));
                let agent = sender.as_ref().map(Sender::names);
                let interval = sender.as_ref().map(|sender| sender.options.interval);
                let prompt = interval.is_some_and(|time| time <= Duration::from_secs(300));
                let dashboard = dashboard::Dashboard::new(language, agent, own, prompt);
                (Some(dashboard), Some(raw))
            }
            None => (None, None),
        };
        if let (None, Some(address)) = (&dashboard, address) {
            log(format_args!("Token Monitor Hub listening on {address}"));
        }
        let watch = server.as_ref().map(hub::Server::watch);
        let serve = async {
            match server {
                Some(server) => server.serve(std::future::pending()).await,
                None => std::future::pending().await,
            }
        };
        let send = async {
            match (&sender, &dashboard) {
                (Some(sender), Some(dashboard)) => sender.run(dashboard).await,
                (Some(sender), None) => sender.run(&Lines).await,
                (None, _) => std::future::pending().await,
            }
        };
        let show = async {
            match (&dashboard, raw) {
                (Some(dashboard), Some(raw)) => dashboard.run(raw, watch).await,
                _ => std::future::pending().await,
            }
        };
        tokio::select! {
            result = serve => result,
            result = send => result,
            result = show => result,
            result = shutdown.requested() => result,
        }
    })
}

/// Something that happens while usage is sent.
enum Note<'a> {
    /// The tools with records that could not be read.
    LeftOut(&'a str),
    /// Another program sends the usage of this computer to this Hub.
    Waiting,
    /// That program has stopped, and this one goes on in its place.
    Turn,
    Sending,
    Shared(&'a Value),
    Failed {
        error: &'a io::Error,
        /// The logs were read, so only the way to the Hub failed.
        scanned: bool,
    },
}

/// Tells the user what the agent does, and says when it goes on.
trait Report {
    /// Before the logs are read.
    async fn scan(&self) {}

    fn scanned(&self, _overview: scan::Overview, _took: Duration) {}

    fn wants_sessions(&self) -> bool {
        false
    }

    /// What the tools said last.
    fn limits(&self, _limits: &Limits) {}

    /// An error ends the agent.
    fn note(&self, note: Note) -> io::Result<()>;

    /// Waits for the next turn. `sent` says that the last one went well.
    async fn wait(&self, delay: Duration, _sent: bool) {
        tokio::time::sleep(delay).await;
    }
}

/// Plain lines, as for a log. The agent goes on when nobody reads them any more, because a service
/// that ends without a failure isn't started again.
struct Lines;

impl Report for Lines {
    fn note(&self, note: Note) -> io::Result<()> {
        match note {
            Note::Waiting => log(
                "Another program sends the usage of this computer to this Hub. This one waits until it stops.",
            ),
            Note::LeftOut(tools) => warn(format_args!("Unreadable records not counted: {tools}")),
            Note::Turn => log("The other program has stopped sending."),
            Note::Sending => (),
            Note::Shared(body) => log(format_args!(
                "Shared {} Today tokens.",
                body["periods"]["today"]["totalTokens"]
            )),
            Note::Failed { error, .. } => warn(format_args!("{error} Retrying.")),
        }
        Ok(())
    }
}

/// The right to send the usage of this computer to a Hub.
enum Turn {
    Now {
        _claim: Option<profile_json::DirectoryLock>,
    },
    /// Another program has it. This is the folder it is taken in, and the name of the Hub.
    Later(PathBuf, String),
}

impl Turn {
    /// `waits` is for an agent that has something else to do in the meantime.
    fn take(folder: Option<&Path>, hub: &str, waits: bool) -> io::Result<Self> {
        match (claim_usage(folder, hub), folder) {
            (Err(error), Some(folder)) if waits && error.kind() == io::ErrorKind::WouldBlock => {
                Ok(Self::Later(folder.to_owned(), hub.to_owned()))
            }
            (claim, _) => Ok(Self::Now { _claim: claim? }),
        }
    }

    /// Waits for it. The result keeps it.
    async fn wait(&self, report: &impl Report) -> io::Result<Option<profile_json::DirectoryLock>> {
        let Self::Later(folder, hub) = self else {
            return Ok(None);
        };
        report.note(Note::Waiting)?;
        let (send, turn) = oneshot::channel();
        this_computer::wait(folder, hub, |claim| _ = send.send(claim));
        let Ok(Ok(claim)) = turn.await else {
            return Ok(unchecked());
        };
        report.note(Note::Turn)?;
        Ok(Some(claim))
    }
}

/// Reads the usage of this computer and sends it when it is its turn.
struct Sender {
    options: Options,
    /// Nothing is sent without one.
    endpoint: Option<Endpoint>,
    device: String,
    identity: Identity,
    cache: PathBuf,
    /// Where the app on this computer has its prices.
    app_cache: Option<PathBuf>,
    _lock: Option<profile_json::DirectoryLock>,
    turn: Turn,
    _temporary: Option<tempfile::TempDir>,
}

impl Sender {
    /// `waits` lets the agent start while another program sends the usage of this computer to its Hub.
    fn open(options: Options, waits: bool) -> io::Result<Self> {
        let folder = this_computer::folder();
        let app_cache = folder.as_deref().and_then(prices::app_cache);
        let mut sender = if options.dry_run {
            let temporary = tempfile::tempdir()?;
            let cache = temporary.path().join("tokscale");
            if options
                .clients
                .iter()
                .any(|client| client.tool == Tool::Cursor)
            {
                scan::stage_cursor_cache(&options.state.join("tokscale"), &cache)?;
            }
            Self {
                endpoint: None,
                device: "dry-run".to_owned(),
                identity: Identity::default(),
                cache,
                app_cache,
                _lock: None,
                turn: Turn::Now { _claim: None },
                _temporary: Some(temporary),
                options,
            }
        } else {
            let endpoint = Endpoint::new(&options.hub, &options.secret).map_err(invalid)?;
            let lock = profile_json::lock_directory(&options.state, ".agent.lock")?;
            let hub = endpoint.hub_name();
            let turn = Turn::take(folder.as_deref(), &hub, waits)?;
            let identity = Identity::open(&options.state, folder.as_deref(), &hub)?;
            Self {
                endpoint: Some(endpoint),
                device: identity.id.clone().unwrap_or_default(),
                identity,
                cache: options.state.join("tokscale"),
                app_cache,
                _lock: Some(lock),
                turn,
                _temporary: None,
                options,
            }
        };
        sender.options.secret.clear();
        std::fs::create_dir_all(&sender.cache)?;
        Ok(sender)
    }

    fn scanner(&self) -> io::Result<scan::Scanner<'_>> {
        let scanner = scan::Scanner::new(
            &self.options.scanner,
            self.options.clients.clone(),
            self.cache.clone(),
        )?;
        #[cfg(windows)]
        let scanner = scanner.with_sources(self.options.scan_wsl, self.options.session_archive)?;
        Ok(scanner)
    }

    /// This computer and the Hub, as a dashboard names them.
    fn names(&self) -> (String, String) {
        let hub = self.endpoint.as_ref().map(|endpoint| {
            let host = endpoint.stream.host_str().unwrap_or_default();
            let port = endpoint.stream.port();
            port.map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
        });
        (self.options.name.clone(), hub.unwrap_or_default())
    }

    async fn run(&self, report: &impl Report) -> io::Result<()> {
        let Options {
            name,
            interval,
            once,
            limits_spend,
            share_lifetime_history,
            history,
            ..
        } = &self.options;
        let scanner = self.scanner()?;
        // Another program asks the tools until it is the turn of this one.
        let _claim = self.turn.wait(report).await?;
        let monitor = crate::system_monitor::service::Monitor::default();
        let hub = self.endpoint.clone();
        if let Some(hub) = hub.filter(|_| self.options.system && !once) {
            monitor.bind(Some(crate::system_monitor::service::Binding {
                device: self.device.clone(),
                hub: Some(hub),
                share: true,
            }));
        }
        let limits = self.limits()?;
        let collect = async || {
            report.scan().await;
            let started = Instant::now();
            if let Some(app) = &self.app_cache {
                prices::update(app, &self.cache);
            }
            let mut overview = scanner
                .overview(
                    report.wants_sessions(),
                    (self.options.sessions).then_some(self.device.as_str()),
                )
                .await?;
            if let Some(tools) = scanner.newly_left_out() {
                report.note(Note::LeftOut(&tools))?;
            }
            if overview.partial && self.endpoint.is_some() {
                report.scanned(overview, started.elapsed());
                return Err(io::Error::other(
                    "Tokscale returned incomplete usage. The Hub kept its last totals.",
                ));
            }
            // A Mac takes seconds to say this, while the Hub and the dashboard go on here.
            let _ = tokio::task::spawn_blocking(crate::device_kind::host).await;
            let mut body = scanner.update(
                &overview.reports,
                overview
                    .graph
                    .as_ref()
                    .filter(|_| *history && !overview.partial)
                    .map(|graph| (graph, *share_lifetime_history, overview.graph_matched)),
                &self.device,
                name,
                *interval,
            )?;
            if let Some(sessions) = overview.shared.take() {
                scan::shared_sessions::add(&mut body, sessions);
            }
            if self.options.projects {
                let projects = scanner.projects(&overview.reports).await;
                crate::hub_wire::add_agent_projects(&mut body, projects.as_ref());
            }
            report.scanned(overview, started.elapsed());
            if let Some(limits) = &limits {
                add_limits(&mut body, limits, *limits_spend).await;
            }
            Ok(body)
        };
        let Some(endpoint) = &self.endpoint else {
            let body = beside(limits.as_ref(), report, collect()).await?;
            return say(serde_json::to_string_pretty(&body)?);
        };
        let client = client()?;
        let mut identity = self.identity.clone();
        #[cfg(desktop)]
        let watcher = (self.options.watch && !once)
            .then(|| scanner.watch())
            .flatten();
        #[cfg(desktop)]
        let changes = watcher.as_ref().map(|watch| &*watch.changed);
        #[cfg(not(desktop))]
        let changes = None;
        let sharing = share(
            collect,
            async |body| {
                upload(&client, endpoint, &self.device, body).await?;
                identity
                    .retire(&self.options.state, &client, endpoint)
                    .await;
                Ok(())
            },
            report,
            *once,
            *interval,
            changes,
        );
        beside(limits.as_ref(), report, sharing).await
    }

    /// Asks the chosen tools for their limits from now on.
    fn limits(&self) -> io::Result<Option<RefCell<Limits>>> {
        let chosen = &self.options.limits;
        if chosen.is_empty() {
            return Ok(None);
        }
        let folder = self.cache.with_file_name("limits");
        let limits = Limits::open(&folder, chosen, &self.device, self.options.interval);
        limits.map(|limits| Some(RefCell::new(limits)))
    }
}

/// How long an upload waits for the first answers. Later ones take what is there.
const FIRST_ANSWERS: Duration = Duration::from_secs(30);

async fn add_limits(body: &mut Value, limits: &RefCell<Limits>, spend: bool) {
    let start = Instant::now();
    while limits.borrow().waits() && start.elapsed() < FIRST_ANSWERS {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if let Some(limits) = limits.borrow().upload(spend) {
        body["limits"] = limits;
    }
}

/// Goes on asking for the limits while `work` runs.
async fn beside<T>(
    limits: Option<&RefCell<Limits>>,
    report: &impl Report,
    work: impl Future<Output = T>,
) -> T {
    let ask = async {
        let Some(limits) = limits else {
            return std::future::pending().await;
        };
        loop {
            limits.borrow_mut().poll();
            report.limits(&limits.borrow());
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    tokio::select! {
        done = work => done,
        done = ask => done,
    }
}

fn client() -> io::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| io::Error::other("Could not start the Hub client."))
}

/// A finished scan, kept so a retry can send it without reading the logs again.
struct Scan {
    body: Value,
    day: NaiveDate,
    at: Instant,
}

impl Scan {
    fn is_current(&self, interval: Duration, now: Instant, today: NaiveDate) -> bool {
        now.saturating_duration_since(self.at) < interval && self.day == today
    }
}

/// Sending a scan again is cheap. A failed scan has to read all the logs again.
fn next_retry(last: Duration, scanned: bool, interval: Duration) -> Duration {
    let longest = if scanned {
        Duration::from_secs(30)
    } else {
        interval
    };
    (last * 2).min(longest)
}

const FIRST_RETRY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1000 });

async fn share(
    mut collect: impl AsyncFnMut() -> io::Result<Value>,
    mut send: impl AsyncFnMut(&Value) -> io::Result<()>,
    report: &impl Report,
    once: bool,
    interval: Duration,
    changes: Option<&tokio::sync::Notify>,
) -> io::Result<()> {
    let mut retry = FIRST_RETRY;
    let mut waiting: Option<Scan> = None;
    loop {
        let result: io::Result<Scan> = async {
            let current = waiting.take().filter(|scan| {
                scan.is_current(interval, Instant::now(), Local::now().date_naive())
            });
            let scan = match current {
                Some(scan) => scan,
                None => {
                    let day = Local::now().date_naive();
                    let body = collect().await?;
                    // The wait after failed scans says nothing about sending.
                    retry = FIRST_RETRY;
                    let at = Instant::now();
                    Scan { body, day, at }
                }
            };
            // Only a finished turn can end the agent.
            let _ = report.note(Note::Sending);
            match send(&scan.body).await {
                Ok(()) => Ok(scan),
                Err(error) => {
                    waiting = Some(scan);
                    Err(error)
                }
            }
        }
        .await;
        let sent = result.is_ok();
        let delay = match result {
            Ok(scan) => {
                report.note(Note::Shared(&scan.body))?;
                if once {
                    return Ok(());
                }
                retry = FIRST_RETRY;
                interval.saturating_sub(scan.at.elapsed()).max(retry)
            }
            Err(error) if once || error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(error);
            }
            Err(error) => {
                report.note(Note::Failed {
                    error: &error,
                    scanned: waiting.is_some(),
                })?;
                let delay = retry;
                retry = next_retry(retry, waiting.is_some(), interval);
                delay.min(interval)
            }
        };
        if let Some(changes) = changes.filter(|_| sent) {
            let normal = report.wait(delay, sent);
            let changed = async {
                changes.notified().await;
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            };
            tokio::select! {
                () = normal => {}
                () = changed => {}
            }
        } else {
            report.wait(delay, sent).await;
        }
    }
}

async fn upload(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    device: &str,
    body: &Value,
) -> io::Result<()> {
    let rejected = || io::Error::other("The Hub did not accept the usage update.");
    let mut bytes = endpoint.upload_limit.fit(serde_json::to_vec(body)?.into());
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(io::Error::other(
            "The usage update exceeds the Hub upload limit.",
        ));
    }
    let post = async |bytes| {
        client
            .post(endpoint.resource(&["ingest"]))
            .header(AUTHORIZATION, endpoint.authorization.clone())
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .header("x-token-monitor-response", "minimal")
            .body::<Bytes>(bytes)
            .send()
            .await
            .map_err(|_| rejected())
    };
    let mut response = post(bytes.clone()).await?;
    // Without days nothing can be left out, so this ends.
    while response.status() == reqwest::StatusCode::PAYLOAD_TOO_LARGE
        && let Some(smaller) = endpoint.upload_limit.refused(&bytes)
    {
        bytes = smaller;
        response = post(bytes.clone()).await?;
    }
    match response.status() {
        reqwest::StatusCode::UNAUTHORIZED => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The Hub rejected the agent secret.",
        )),
        reqwest::StatusCode::OK => {
            let ack: Value = read_json(&mut response, 16 * 1024)
                .await
                .map_err(|_| rejected())?;
            if ack["ok"] == true && ack["deviceId"] == device {
                Ok(())
            } else {
                Err(rejected())
            }
        }
        _ => Err(rejected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_from_before_setup_needs_no_saved_role() {
        let command = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsString::from).collect();
            Command::parse(&args).unwrap()
        };
        assert!(command(&[]).is_older_service(true, false));
        assert!(!command(&[]).is_older_service(true, true));
        assert!(!command(&[]).is_older_service(false, false));
        for named in [&["run"][..], &["run", "agent"], &["agent"], &["status"]] {
            assert!(!command(named).is_older_service(true, false), "{named:?}");
        }
    }

    #[test]
    fn an_agent_with_a_hub_waits_until_the_other_program_stops() {
        struct Told(std::cell::RefCell<Vec<&'static str>>);
        impl Report for Told {
            fn note(&self, note: Note) -> io::Result<()> {
                self.0.borrow_mut().push(match note {
                    Note::Waiting => "waiting",
                    Note::Turn => "turn",
                    _ => "other",
                });
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let folder = Some(root.path());
        let app = this_computer::claim(root.path(), "one").unwrap();
        // What another program sends to another Hub is no reason to wait.
        let other = Turn::take(folder, "two", false).unwrap();
        assert!(matches!(other, Turn::Now { _claim: Some(_) }));
        assert!(Turn::take(folder, "one", false).is_err());
        let turn = Turn::take(folder, "one", true).unwrap();
        let told = Told(Default::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut wait = std::pin::pin!(turn.wait(&told));
            let early = tokio::time::timeout(Duration::from_millis(100), &mut wait).await;
            assert!(early.is_err());
            assert_eq!(*told.0.borrow(), ["waiting"]);
            drop(app);
            let claim = wait.await.unwrap();
            assert!(claim.is_some() && this_computer::claim(root.path(), "one").is_err());
            assert_eq!(*told.0.borrow(), ["waiting", "turn"]);
            drop(claim);
        });
        // Nothing to wait for.
        let turn = Turn::take(folder, "one", true).unwrap();
        assert!(matches!(turn, Turn::Now { _claim: Some(_) }));
        assert!(runtime.block_on(turn.wait(&told)).unwrap().is_none());
        assert_eq!(told.0.borrow().len(), 2);
        // Without the lock file nothing says that the other program has stopped.
        let turn = Turn::Later(root.path().join("missing"), "one".into());
        assert!(runtime.block_on(turn.wait(&told)).unwrap().is_none());
        assert_eq!(told.0.borrow()[2..], ["waiting"]);
    }

    #[cfg(desktop)]
    #[tokio::test]
    async fn an_upload_has_the_limits_once_the_tools_have_answered() {
        struct Shown(RefCell<Vec<limits::Row>>);
        impl Report for Shown {
            fn limits(&self, limits: &Limits) {
                *self.0.borrow_mut() = limits.rows(Language::English);
            }

            fn note(&self, _: Note) -> io::Result<()> {
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let limits = crate::windows::agent_limits::tests::stand_in(root.path());
        let limits = RefCell::new(limits);
        let shown = Shown(RefCell::default());
        let mut body = serde_json::json!({"deviceId": "generated"});
        assert!(limits.borrow().upload(false).is_none());
        beside(Some(&limits), &shown, add_limits(&mut body, &limits, false)).await;
        assert_eq!(body["limits"]["providers"][0]["provider"], "kiro");
        assert_eq!(body["limits"]["providers"][0]["status"], "ok");
        // The dashboard gets them with the next look.
        let next = tokio::time::sleep(Duration::from_millis(1_100));
        beside(Some(&limits), &shown, next).await;
        assert_eq!(shown.0.borrow()[0].left, 25.0);
    }

    #[test]
    fn a_missing_option_value_cannot_consume_dry_run() {
        for option in [
            "--name",
            "--scanner",
            "--hub",
            "--state-dir",
            "--clients",
            "--interval",
        ] {
            assert!(Options::parse([option, "--dry-run"].into_iter().map(OsString::from)).is_err());
        }
        assert!(
            Options::parse(["--dry-run"].into_iter().map(OsString::from))
                .unwrap()
                .unwrap()
                .dry_run
        );
    }

    #[test]
    fn commands_are_told_from_options_and_a_role_can_follow_run() {
        let parse =
            |args: &[&str]| Command::parse(&args.iter().map(OsString::from).collect::<Vec<_>>());
        let start = |role, plain| Command::Start { role, plain };
        for (args, command) in [
            (&[][..], start(None, false)),
            (&["both"], start(Some(Role::Both), false)),
            (&["run"], start(None, true)),
            (&["run", "hub"], start(Some(Role::Hub), true)),
            (&["setup"], Command::Setup { plain: false }),
            (&["setup", "--plain"], Command::Setup { plain: true }),
            (&["status"], Command::Status),
            (&["doctor"], Command::Status),
            (&["once"], Command::Once),
            (&["preview"], Command::Preview),
            (&["--hub", "https://hub.example"], Command::Options),
            (&["-h"], Command::Options),
        ] {
            assert_eq!(parse(args).unwrap(), command, "{args:?}");
        }
        for args in [
            &["start"][..],
            &["run", "setup"],
            &["run", "agent", "hub"],
            &["setup", "--hub"],
            &["status", "--plain"],
            &["agent", "hub"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_agent_uses_the_id_of_the_app_and_never_sends_beside_it() {
        let root = tempfile::tempdir().unwrap();
        let (state, app) = (root.path().join("agent"), root.path().join("app"));
        std::fs::create_dir_all(&state).unwrap();
        let open = |shared| Identity::open(&state, shared, "one").unwrap().id;
        let own = open(None);
        assert_eq!(open(Some(&app)), own);
        assert_eq!(this_computer::device(&app), own);
        let id = uuid::Uuid::new_v4().to_string();
        for id in [&id, "Desk PC"] {
            this_computer::set_device(&app, id).unwrap();
            assert_eq!(open(Some(&app)).as_deref(), Some(id));
            assert_eq!(open(None).as_deref(), Some(id));
        }
        // The agent before chosen IDs reads its file as strictly as this.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Before {
            id: Option<uuid::Uuid>,
            earlier: Option<uuid::Uuid>,
            hub: Option<String>,
        }
        let before = |app: &Path| {
            let file = std::fs::read(state.join(IDENTITY)).unwrap();
            assert_eq!(
                serde_json::from_slice::<Before>(&file).unwrap().id,
                this_computer::random(app).map(|id| id.parse().unwrap())
            );
        };
        before(&app);
        // It can have sent under the random ID, which must not count beside the chosen one.
        let identity = Identity::open(&state, Some(&app), "two").unwrap();
        assert_eq!(identity.id.as_deref(), Some("Desk PC"));
        assert_eq!(identity.earlier.as_ref(), Some(&id));
        // Without a chosen ID there is one file again.
        this_computer::set_device(&app, &id).unwrap();
        let identity = Identity::open(&state, Some(&app), "one").unwrap();
        assert_eq!(identity.earlier.as_deref(), Some("Desk PC"));
        before(&app);
        let done = Identity {
            earlier: None,
            hub: None,
            ..identity
        };
        done.save(&state).unwrap();
        assert!(!state.join(CHOSEN).exists());
        before(&app);

        let sending = claim_usage(Some(&app), "one").unwrap();
        assert!(sending.is_some());
        assert!(claim_usage(Some(&app), "two").unwrap().is_some());
        let refused = claim_usage(Some(&app), "one").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::WouldBlock);
        assert!(claim_usage(None, "one").unwrap().is_none());
        // Another program only looks whether someone sends.
        let looks = this_computer::claim(&app, "three").unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            drop(looks);
        });
        assert!(claim_usage(Some(&app), "three").unwrap().is_some());
        // The app still opens for the first time after that, because the setup is elsewhere.
        #[cfg(windows)]
        {
            let settings = settings::folder().unwrap();
            let shared = this_computer::folder().unwrap();
            assert!(settings.parent() == shared.parent() && settings != shared);
            let files = std::fs::read_dir(&app).unwrap().map(|file| file.unwrap());
            let mut names = files.map(|file| file.file_name().into_string().unwrap());
            assert!(names.all(|name| this_computer::is_shared_file(&name)));
        }
        std::fs::write(root.path().join("file"), "").unwrap();
        assert!(
            claim_usage(Some(&root.path().join("file")), "one")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_earlier_id_leaves_its_hub_once() {
        use std::io::{Read, Write};
        let root = tempfile::tempdir().unwrap();
        let (state, app) = (root.path().join("agent"), root.path().join("app"));
        std::fs::create_dir_all(&state).unwrap();
        let open = |shared, hub| Identity::open(&state, shared, hub).unwrap();
        let own = open(None, "one").id.unwrap();
        this_computer::set_device(&app, &uuid::Uuid::new_v4().to_string()).unwrap();
        assert_eq!(open(Some(&app), "one").earlier.as_ref(), Some(&own));
        // Another Hub never had it, and the file keeps it for the one that did.
        assert_eq!(open(Some(&app), "two").earlier, None);
        let mut identity = open(Some(&app), "one");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let hub = std::thread::spawn(move || {
            ["500 Broken", "200 OK"].map(|status| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let answer =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                stream.write_all(answer.as_bytes()).unwrap();
                let request = String::from_utf8(request).unwrap();
                request.lines().next().unwrap().to_owned()
            })
        });
        let endpoint = Endpoint::new(&address, "generated-secret").unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let retire = |identity: &mut Identity| {
            runtime.block_on(identity.retire(&state, &client, &endpoint));
            open(Some(&app), "one").earlier
        };
        // A Hub that fails isn't asked again with every upload.
        for _ in 0..3 {
            assert_eq!(retire(&mut identity).as_ref(), Some(&own));
        }
        identity.failed = None;
        for _ in 0..2 {
            assert_eq!(retire(&mut identity), None);
        }
        let asked = format!("DELETE /api/devices/{own} HTTP/1.1");
        assert_eq!(hub.join().unwrap(), [asked.clone(), asked]);
    }

    #[test]
    fn a_retry_sends_the_same_scan_until_it_is_due_again() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        for (interval, scans) in [(300_000, 1), (1, 2)] {
            let (mut collected, mut sent) = (0, Vec::new());
            let result = runtime.block_on(share(
                async || {
                    collected += 1;
                    Ok(Value::from(collected))
                },
                async |body| {
                    sent.push(body.clone());
                    // The second refusal ends the loop.
                    Err(match sent.len() {
                        1 => io::ErrorKind::Other,
                        _ => io::ErrorKind::PermissionDenied,
                    }
                    .into())
                },
                &Lines,
                false,
                Duration::from_millis(interval),
                None,
            ));
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(sent, [1, scans].map(Value::from));
        }
        let today = "2026-12-22".parse().unwrap();
        let at = Instant::now();
        let scan = Scan {
            body: Value::Null,
            day: today,
            at,
        };
        let interval = Duration::from_secs(300);
        assert!(scan.is_current(interval, at, today));
        assert!(!scan.is_current(interval, at + interval, today));
        assert!(!scan.is_current(interval, at, today.succ_opt().unwrap()));
    }

    #[tokio::test]
    async fn only_a_wrong_secret_ends_the_agent() {
        use axum::{Router, http::StatusCode, routing::post};
        for (status, kind) in [
            (StatusCode::FORBIDDEN, io::ErrorKind::Other),
            (StatusCode::UNAUTHORIZED, io::ErrorKind::PermissionDenied),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let router = Router::new().route("/api/ingest", post(move || async move { status }));
            let server = tokio::spawn(async move { axum::serve(listener, router).await });
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let endpoint = Endpoint::new(&address, "generated-secret").unwrap();
            let result = upload(&client, &endpoint, "generated", &Value::Null).await;
            assert_eq!(result.unwrap_err().kind(), kind);
            server.abort();
        }
    }

    #[tokio::test]
    async fn a_hub_that_refuses_a_large_update_gets_fewer_days_from_then_on() {
        let body = crate::hub_wire::large_update("generated");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        // The second Hub has no room for any day.
        for (limit, room) in [(1024 * 1024, true), (720 * 1024, false)] {
            let (address, mut received) = crate::hub_wire::small_hub(limit).await;
            let endpoint = Endpoint::new(&address, "generated-secret").unwrap();
            let mut seen = Vec::new();
            for _ in 0..2 {
                let sent = upload(&client, &endpoint, "generated", &body).await;
                sent.unwrap();
            }
            while let Ok(update) = received.try_recv() {
                seen.push(update);
            }
            assert_eq!(seen[0].1, 366);
            assert_eq!(
                seen.iter().filter(|(size, _)| *size > limit).count(),
                if room { 1 } else { 2 }
            );
            let (size, days) = *seen.last().unwrap();
            assert!(size <= limit && (days > 30) == room, "{size} {days}");
        }
    }

    #[test]
    fn a_scan_that_keeps_failing_waits_for_the_interval() {
        let interval = Duration::from_secs(300);
        let longest = |scanned| {
            (0..20).fold(Duration::from_secs(1), |last, _| {
                next_retry(last, scanned, interval)
            })
        };
        assert_eq!(longest(true), Duration::from_secs(30));
        assert_eq!(longest(false), interval);
    }

    #[tokio::test]
    async fn a_finished_scan_is_sent_again_soon_after_many_failed_ones() {
        let mut scans = 0;
        let mut sent = Vec::new();
        let result = share(
            async || {
                scans += 1;
                if scans > 5 {
                    Ok(Value::Null)
                } else {
                    Err(io::Error::other("generated scan failure"))
                }
            },
            async |_| {
                sent.push(Instant::now());
                Err(match sent.len() {
                    1 => io::Error::other("generated Hub failure"),
                    _ => io::ErrorKind::PermissionDenied.into(),
                })
            },
            &Lines,
            false,
            Duration::from_secs(60),
            None,
        )
        .await;
        assert!(result.is_err());
        assert_eq!((scans, sent.len()), (6, 2));
        assert!(sent[1] - sent[0] < FIRST_RETRY * 16);
    }

    #[test]
    fn explicit_client_variants_keep_their_scanner_scope() {
        let clients = parse_clients("devin-cli, devin-desktop, devin-cli").unwrap();
        assert_eq!(
            clients.iter().map(|client| client.id).collect::<Vec<_>>(),
            ["devin-cli", "devin-desktop"]
        );
        assert_eq!(parse_clients("mimo").unwrap()[0].id, "micode");
    }
}

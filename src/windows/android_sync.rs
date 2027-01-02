use super::appearance::Palette;
use super::hub_networks::{self, Network, is_tailscale};
use super::hub_receiver::{SPEND, ask_for_titles, lifetime_history_row, spend_row};
use super::keyring_gate::Gate;
use super::own_hub::Choices;
use super::pair_phone::{self, PairPhone, Reach, State};
use super::secret_clipboard;
use crate::desktop_locale::{self, Language, fill, phrase};
use crate::desktop_look::icons;
use crate::desktop_look::rows::{self, menu, note, rule, switch_row};
use crate::hub::{self, Hub, HubSettings};
use crate::hub_client::Endpoint;
use crate::profile_json;
use crate::secrets;
use chrono::{DateTime, Utc};
use eframe::egui::{self, Color32, RichText, Ui};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{mem, str};
use zeroize::Zeroizing;

const SETTINGS_VERSION: u8 = 1;
const DEFAULT_PORT: u16 = 17324;
const MAX_SETTINGS_BYTES: u64 = 16 * 1024;
const RETRY_START: Duration = Duration::from_secs(5);
/// How often a Hub that is open on networks looks at them while the panel is closed.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// How long a list of addresses counts while the panel is open.
const LIST_AGAIN: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(60);
const LOCKED: &str =
    "Could not open the saved Hub settings. Choose Host hub on this device to try again.";
const SECRET_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

#[derive(Deserialize, Serialize)]
struct SavedPairing {
    version: u8,
    enabled: bool,
    address: SocketAddrV4,
    protected_secret: Vec<u8>,
    #[serde(default)]
    accept_titles: bool,
    /// Whether the limits have what was spent from balances.
    #[serde(default)]
    share_spend: bool,
    #[serde(default)]
    share_lifetime_history: bool,
    /// What this computer shows of its own sessions on this Hub.
    #[serde(default)]
    share_sessions: bool,
    #[serde(default)]
    share_details: bool,
    #[serde(default)]
    share_projects: bool,
    #[serde(default)]
    share_titles: bool,
    /// Whether the Hub is open on the home network and Tailscale together. `address` is then the
    /// one at home, which is also what an earlier version of this app opens.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    networks: bool,
    /// Stands for the router of the home network. Empty if the system didn't tell.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    router: String,
    /// When a phone read this Hub last, in seconds since 1970. Zero if none did with this secret.
    #[serde(default, skip_serializing_if = "is_zero")]
    phone: i64,
    /// Where a reverse proxy on this PC serves the Hub, or empty. The Hub itself then only
    /// listens on this PC, whatever `address` says.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    https: String,
}

impl SavedPairing {
    fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SETTINGS_BYTES {
            return Err(invalid_settings());
        }
        let saved: Self = serde_json::from_slice(&bytes).map_err(|_| invalid_settings())?;
        if saved.version != SETTINGS_VERSION
            || !hub::allowed_bind(*saved.address.ip())
            || saved.address.port() == 0
            || saved.protected_secret.is_empty()
        {
            return Err(invalid_settings());
        }
        Ok(saved)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        // The application holds the profile lock. A restart can reuse staging
        // if a previous save stopped before the atomic rename.
        let staging = path.with_extension("tmp");
        let mut file = File::create(&staging)?;
        serde_json::to_writer(&mut file, self)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        crate::replace_file::replace(&staging, path)
    }

    /// The details and the names of projects belong to the sessions.
    fn choices(&self) -> Choices {
        Choices {
            spend: self.share_spend,
            lifetime_history: self.share_lifetime_history,
            sessions: self.share_sessions,
            details: self.share_sessions && self.share_details,
            projects: self.share_sessions && self.share_projects,
            titles: self.share_sessions && self.accept_titles && self.share_titles,
        }
    }

    fn choose(&mut self, choices: Choices) {
        self.share_spend = choices.spend;
        self.share_lifetime_history = choices.lifetime_history;
        self.share_sessions = choices.sessions;
        self.share_details = choices.sessions && choices.details;
        self.share_projects = choices.sessions && choices.projects;
        self.share_titles = choices.sessions && choices.titles;
    }

    fn secret(&self) -> io::Result<Zeroizing<String>> {
        let bytes = Zeroizing::new(secrets::unprotect(&self.protected_secret, None)?);
        if bytes.len() != 26 || !bytes.iter().all(|byte| SECRET_ALPHABET.contains(byte)) {
            return Err(invalid_settings());
        }
        let secret = str::from_utf8(&bytes).map_err(|_| invalid_settings())?;
        Ok(Zeroizing::new(secret.to_owned()))
    }

    /// The address that is always open. On networks the Hub opens theirs besides this one, so it
    /// also runs while there is none.
    fn bind(&self) -> SocketAddrV4 {
        let this_pc = self.networks || !self.https.is_empty();
        let ip = if this_pc {
            Ipv4Addr::LOCALHOST
        } else {
            *self.address.ip()
        };
        SocketAddrV4::new(ip, self.address.port())
    }

    /// Opens the address without serving it, so a Hub that is running can stay
    /// up until this succeeds.
    fn listen(&self, profile: &Path) -> io::Result<(TcpListener, HubSettings)> {
        // A damaged HTTPS address must not open the plain HTTP port to the network instead.
        https_address(&self.https)
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        let settings = HubSettings::new(&self.bind().to_string(), self.secret()?.to_string())?
            .in_profile(profile)
            .with_session_titles(self.accept_titles);
        Ok((settings.listen()?, settings))
    }
}

fn is_zero(time: &i64) -> bool {
    *time == 0
}

fn invalid_settings() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid Android Sync settings")
}

/// The address that devices use for a reverse proxy on this PC, with its port. Empty stays
/// empty. The message never repeats what was typed, because that can hold a password.
fn https_address(typed: &str) -> Result<String, &'static str> {
    const INVALID: &str = "Enter an HTTPS Hub address with only a host name and an optional port.";
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(String::new());
    }
    let authority = typed
        .get(..8)
        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))
        .map(|_| typed[8..].strip_suffix('/').unwrap_or(&typed[8..]))
        .ok_or(INVALID)?;
    let plain = |c: char| !c.is_whitespace() && !c.is_control() && !"\\/?#@".contains(c);
    if authority.is_empty() || typed.len() > 512 || !authority.chars().all(plain) {
        return Err(INVALID);
    }
    let url = Url::parse(typed).map_err(|_| INVALID)?;
    let port = url.port_or_known_default().filter(|port| *port != 0);
    match (url.host_str(), port) {
        (Some(host), Some(port)) => Ok(format!("https://{host}:{port}")),
        _ => Err(INVALID),
    }
}

fn new_secret() -> io::Result<Zeroizing<String>> {
    let mut random = Zeroizing::new([0u8; 26]);
    secrets::random(&mut *random)?;
    let mut secret = Zeroizing::new(String::with_capacity(random.len()));
    secret.extend(
        random
            .iter()
            .map(|byte| char::from(SECRET_ALPHABET[usize::from(byte & 31)])),
    );
    Ok(secret)
}

fn address_label(address: Ipv4Addr, language: Language) -> String {
    if address.is_loopback() {
        return language.fill("{address} (this PC only)", &[("address", &address)]);
    }
    if is_tailscale(address) {
        return language.fill("{address} (Tailscale range)", &[("address", &address)]);
    }
    address.to_string()
}

fn start_error(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::AddrInUse => "Port {port} already in use. Choose another port.",
        io::ErrorKind::AddrNotAvailable => "That address is unavailable. Choose a current address.",
        io::ErrorKind::InvalidInput => {
            "The saved HTTPS address is damaged, so the Hub did not start. Correct it and choose Save."
        }
        io::ErrorKind::PermissionDenied => "Windows did not allow a Hub on that address and port.",
        _ => "Could not start the Hub. Check the address and regenerate the secret.",
    }
}

pub struct AndroidSync {
    path: PathBuf,
    saved: Option<SavedPairing>,
    /// The saved file exists, but its first read failed.
    unreadable: bool,
    address: Option<Ipv4Addr>,
    /// Whether the home network and Tailscale are chosen in the panel.
    networks: bool,
    /// The network this computer is in now becomes the one at home with the next save.
    here: bool,
    port: String,
    /// The HTTPS address in the panel.
    https: String,
    /// Opens the advanced settings once, after an HTTPS address was saved in them.
    show_advanced: bool,
    /// The networks this computer is in, and how it finds them.
    found: Vec<Network>,
    find: fn() -> Vec<Network>,
    /// When they were listed.
    listed: Instant,
    /// Why the Hub isn't open on a network that is there.
    closed: Option<&'static str>,
    message: Option<(bool, &'static str)>,
    /// The port a message is about.
    tried_port: u16,
    retry: Option<(Instant, Duration)>,
    revealed_secret: Option<Zeroizing<String>>,
    confirm_reset: bool,
    /// Asks before the titles of this computer go to its Hub.
    confirm_titles: bool,
    /// The QR code for a phone.
    pair: PairPhone,
    waiting: Option<Waiting>,
    gate: Gate,
}

/// What goes on once the keyring of this computer has answered.
#[derive(Clone, Copy, PartialEq)]
enum Waiting {
    Resume,
    Save,
    Rotate,
}

impl AndroidSync {
    pub fn open(profile: &Path) -> (Self, Option<Hub>) {
        let path = profile.join("android-sync.json");
        let loaded = SavedPairing::load(&path);
        let message = match loaded.as_ref().map_err(io::Error::kind) {
            Ok(_) | Err(io::ErrorKind::NotFound) => None,
            Err(io::ErrorKind::InvalidData) => Some(
                "The saved Hub settings are damaged. Host the hub again to set up a new secret.",
            ),
            Err(_) => Some(LOCKED),
        };
        let mut sync = Self {
            path,
            saved: loaded.ok(),
            unreadable: message.is_some(),
            address: None,
            networks: false,
            here: false,
            port: String::new(),
            https: String::new(),
            show_advanced: false,
            found: Vec::new(),
            find: hub_networks::current,
            listed: Instant::now(),
            closed: None,
            message: message.map(|message| (true, message)),
            tried_port: 0,
            retry: None,
            revealed_secret: None,
            confirm_reset: false,
            confirm_titles: false,
            pair: PairPhone::default(),
            waiting: None,
            gate: Gate::default(),
        };
        sync.reset_draft();
        let hub = sync.resume(RETRY_START);
        (sync, hub)
    }

    /// Shows the saved address and port in the panel again.
    fn reset_draft(&mut self) {
        let saved = self.saved.as_ref().map(|saved| saved.address);
        self.address = saved.map(|address| *address.ip());
        self.networks = self.saved.as_ref().is_some_and(|saved| saved.networks);
        self.here = false;
        self.port = saved
            .map_or(DEFAULT_PORT, |address| address.port())
            .to_string();
        let https = self.saved.as_ref().map(|saved| saved.https.clone());
        self.https = https.unwrap_or_default();
        self.show_advanced = !self.https.is_empty();
    }

    /// Reads settings that failed to load at startup. Only a damaged file is
    /// set aside, so a file that was in use keeps its secret.
    fn recover(&mut self) -> Result<(), &'static str> {
        if self.unreadable {
            self.saved = match profile_json::recover(&self.path, SavedPairing::load) {
                Ok(saved) => saved,
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(_) => return Err(LOCKED),
            };
            self.unreadable = false;
        }
        Ok(())
    }

    /// Starts the saved pairing. The network or Tailscale can come up after
    /// Windows signs in, so a missing address is tried again after `wait`.
    fn resume(&mut self, wait: Duration) -> Option<Hub> {
        let saved = self.saved.as_ref().filter(|saved| saved.enabled)?;
        if !Gate::is_open() && self.waiting != Some(Waiting::Resume) {
            self.waiting = Some(Waiting::Resume);
            return None;
        }
        let opened = saved.listen(self.profile());
        self.serve(opened, wait)
    }

    fn serve(
        &mut self,
        opened: io::Result<(TcpListener, HubSettings)>,
        wait: Duration,
    ) -> Option<Hub> {
        self.retry = None;
        self.tried_port = self.saved.as_ref()?.address.port();
        match opened.and_then(|(listener, settings)| Hub::start_on(listener, settings)) {
            Ok(hub) => {
                self.message = None;
                let mut hub = Some(hub);
                self.follow_networks(&mut hub);
                hub
            }
            Err(error) => {
                let message = if error.kind() == io::ErrorKind::AddrNotAvailable {
                    self.retry = Some((Instant::now() + wait, wait));
                    "The saved address is not available yet. The Hub starts when it is."
                } else {
                    start_error(&error)
                };
                self.message = Some((true, message));
                None
            }
        }
    }

    /// Returns true when a waiting pairing starts sharing.
    pub fn poll(&mut self, ctx: &egui::Context, hub: &mut Option<Hub>) -> bool {
        self.remember_phone(hub.as_ref());
        if let Some(waiting) = self.waiting
            && self.gate.answered(ctx, waiting != Waiting::Resume)
        {
            // Without the key each of these says why it can't go on.
            let before = hub.is_some();
            match waiting {
                Waiting::Resume if hub.is_none() => *hub = self.resume(RETRY_START),
                Waiting::Resume => (),
                Waiting::Save => self.save_now(hub),
                Waiting::Rotate => self.rotate_now(hub.as_ref()),
            }
            self.waiting = None;
            return hub.is_some() != before;
        }
        if hub.is_some() && self.uses_networks() {
            if self.listed.elapsed() >= LOOK_AGAIN {
                self.follow_networks(hub);
            }
            ctx.request_repaint_after(LOOK_AGAIN.saturating_sub(self.listed.elapsed()));
        }
        let Some((due, wait)) = self.retry else {
            return false;
        };
        // Choosing another address or port replaces the saved pairing.
        if hub.is_some() || self.changed() {
            self.retry = None;
            return false;
        }
        if Instant::now() >= due {
            *hub = self.resume((wait * 2).min(RETRY_MAX));
        }
        if let Some((due, _)) = self.retry {
            ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        hub.is_some()
    }

    /// Saves when a phone read the Hub last, and nothing else about it.
    fn remember_phone(&mut self, hub: Option<&Hub>) {
        let (Some(phone), Some(saved)) = (hub.and_then(Hub::phone), &mut self.saved) else {
            return;
        };
        let at = phone.at.timestamp();
        // While it is connected, now and then is enough.
        let wait = if phone.connected && saved.phone != 0 {
            10 * 60
        } else {
            1
        };
        if at - saved.phone >= wait {
            saved.phone = at;
            let _ = saved.save(&self.path);
        }
    }

    /// The phone that has this Hub.
    fn phone(&self, hub: &Hub) -> Option<hub::Phone> {
        hub.phone().or_else(|| {
            let at = self.saved.as_ref()?.phone;
            Some(hub::Phone {
                connected: false,
                count: 0,
                at: DateTime::from_timestamp(at, 0).filter(|_| at != 0)?,
                called: None,
                joined: 0,
            })
        })
    }

    fn profile(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }

    pub fn refresh_addresses(&mut self) {
        self.listed = Instant::now();
        self.found = (self.find)();
    }

    /// Whether the Hub that is saved is open on the home network and Tailscale.
    fn uses_networks(&self) -> bool {
        let saved = self.saved.as_ref();
        saved.is_some_and(|saved| saved.networks && saved.https.is_empty())
    }

    /// Lists the networks for the page. The Hub follows what the page shows.
    fn look_again(&mut self, hub: &mut Option<Hub>) {
        self.refresh_addresses();
        self.follow_networks(hub);
    }

    /// Opens the Hub on the chosen networks that are there now, and closes it on all others.
    fn follow_networks(&mut self, hub: &mut Option<Hub>) {
        let Some(hub) = hub else {
            return;
        };
        self.closed = None;
        let mut wanted = Vec::new();
        if self.uses_networks()
            && let Some(saved) = &mut self.saved
        {
            self.listed = Instant::now();
            self.found = (self.find)();
            let port = saved.address.port();
            let at = |ip: Ipv4Addr| SocketAddr::from((ip, port));
            let open = |ip| hub.more_addresses().contains(&at(ip));
            let home = hub_networks::home(&self.found, *saved.address.ip(), &saved.router, open);
            if let Some(home) = home.filter(|home| home != saved.address.ip()) {
                if self.address == Some(*saved.address.ip()) {
                    self.address = Some(home);
                }
                saved.address.set_ip(home);
                // The Hub finds the address again after a restart if this can't be saved.
                let _ = saved.save(&self.path);
            }
            let tailscale = hub_networks::tailscale(&self.found);
            wanted.extend(home.into_iter().chain(tailscale).map(at));
        }
        for address in hub.more_addresses().to_vec() {
            if !wanted.contains(&address) {
                hub.close_address(address);
            }
        }
        for address in wanted {
            if !hub.more_addresses().contains(&address)
                && let Err(error) = hub.open_address(address)
            {
                self.closed = Some(start_error(&error));
                self.tried_port = address.port();
            }
        }
    }

    pub fn conceal(&mut self) {
        self.revealed_secret = None;
        self.confirm_reset = false;
        self.pair.close();
    }

    /// Whether hosting is the chosen sync method, even if the Hub can't start.
    pub fn enabled(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| saved.enabled)
    }

    /// Turns hosting on for this PC only. Any other address has to be chosen in the
    /// panel, even if an earlier session used it.
    pub fn host(&mut self, hub: &mut Option<Hub>) {
        if let Err(message) = self.recover() {
            self.message = Some((true, message));
            return;
        }
        self.reset_draft();
        self.address = Some(Ipv4Addr::LOCALHOST);
        self.networks = false;
        self.save(hub);
    }

    /// Opens the Hub on the home network and Tailscale. `here` makes the network that this
    /// computer is in now the one at home.
    fn host_networks(&mut self, here: bool, hub: &mut Option<Hub>) {
        self.refresh_addresses();
        if here || !self.networks {
            let last = self.address.filter(|_| !here);
            let home = hub_networks::offered(&self.found, last).map(|network| network.address);
            let tailscale = || hub_networks::tailscale(&self.found);
            self.address = Some(home.or_else(tailscale).unwrap_or(Ipv4Addr::LOCALHOST));
        }
        self.networks = true;
        self.here = here;
        self.save(hub);
    }

    pub fn benchmark_host(&mut self, port: u16, hub: &mut Option<Hub>) {
        self.address = Some(Ipv4Addr::LOCALHOST);
        self.networks = false;
        self.port = port.to_string();
        self.save(hub);
    }

    /// Lets two loopback addresses stand for the networks of this computer.
    pub fn benchmark_networks(&mut self) {
        self.find = || {
            let network = |last, tailscale| Network {
                address: Ipv4Addr::new(127, 0, 0, last),
                tailscale,
                router: (!tailscale).then(|| "generated".to_owned()),
            };
            vec![network(3, true), network(2, false)]
        };
        self.refresh_addresses();
    }

    /// Opens the Hub on both networks, or shows a way to pair.
    pub fn benchmark_pairing(&mut self, manual: Option<bool>, hub: &mut Option<Hub>) {
        if let Some(manual) = manual {
            self.pair.benchmark(manual);
        } else {
            self.host_networks(false, hub);
        }
    }

    /// Reads the Hub as a phone does, until the app ends.
    pub fn benchmark_phone(&self, hub: Option<&Hub>) {
        let secret = self.saved.as_ref().and_then(|saved| saved.secret().ok());
        let Some((hub, secret)) = hub.zip(secret) else {
            return;
        };
        let at = *hub.more_addresses().first().unwrap_or(&hub.address);
        std::thread::spawn(move || -> io::Result<u64> {
            let mut stream = read_as_phone(at, &secret, "")?;
            io::copy(&mut stream, &mut io::sink())
        });
    }

    /// Hosts on the address and port in the panel.
    fn save(&mut self, hub: &mut Option<Hub>) {
        if Gate::is_open() {
            self.save_now(hub);
        } else {
            self.waiting = Some(Waiting::Save);
        }
    }

    fn save_now(&mut self, hub: &mut Option<Hub>) {
        if let Err(message) = self.start(hub) {
            self.message = Some((true, message));
        }
    }

    pub fn turn_off(&mut self, hub: &mut Option<Hub>) {
        self.message = self.stop(hub).err().map(|message| (true, message));
    }

    /// A running Hub keeps serving until the new address is open and saved.
    fn start(&mut self, hub: &mut Option<Hub>) -> Result<(), &'static str> {
        let https = https_address(&self.https)?;
        // Saved like this too, so an earlier version stays on this PC as well.
        let address = if https.is_empty() {
            self.address.ok_or("Choose a local address first.")?
        } else {
            Ipv4Addr::LOCALHOST
        };
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or("Enter a port from 1 to 65535.")?;
        let protected_secret = if let Some(saved) = &self.saved {
            saved.protected_secret.clone()
        } else {
            let secret = new_secret().map_err(|_| "Could not generate a pairing secret.")?;
            secrets::protect(secret.as_bytes(), None)
                .map_err(|_| "Windows could not protect the pairing secret.")?
        };
        self.tried_port = port;
        // Another port or name keeps the network at home, also from somewhere else.
        let kept = self
            .saved
            .as_ref()
            .filter(|_| !self.here)
            .filter(|saved| saved.networks && self.networks && *saved.address.ip() == address);
        let router = if let Some(saved) = kept {
            saved.router.clone()
        } else {
            let mut found = self.found.iter().filter(|_| self.networks);
            let home = found.find(|network| network.address == address);
            home.and_then(|network| network.router.clone())
                .unwrap_or_default()
        };
        let mut next = SavedPairing {
            version: SETTINGS_VERSION,
            enabled: true,
            address: SocketAddrV4::new(address, port),
            protected_secret,
            accept_titles: self.accepts_titles(),
            share_spend: false,
            share_lifetime_history: false,
            share_sessions: false,
            share_details: false,
            share_projects: false,
            share_titles: false,
            networks: self.networks && https.is_empty(),
            router,
            phone: self.saved.as_ref().map_or(0, |saved| saved.phone),
            https,
        };
        next.choose(self.choices());
        let bind = next.bind().into();
        // Phones that are connected would stay, so a Hub that leaves the networks starts anew.
        let leaves = |hub: &Hub| !next.networks && !hub.more_addresses().is_empty();
        // Only what devices are told changes, so the running Hub keeps its socket.
        if (hub.as_ref()).is_some_and(|hub| hub.address == bind && !leaves(hub)) {
            next.save(&self.path)
                .map_err(|_| "Could not save the Hub settings. Try again.")?;
            self.saved = Some(next);
            self.message = None;
            self.reset_draft();
            self.follow_networks(hub);
            return Ok(());
        }
        let running = hub.is_some();
        // The Hub itself can have the address already.
        if hub
            .as_ref()
            .is_some_and(|hub| hub.address == bind || hub.more_addresses().contains(&bind))
        {
            *hub = None;
        }
        // The same port on another address is a separate socket, so both can be
        // open at once.
        let opened = next.listen(self.profile());
        if running && let Err(error) = &opened {
            let message = start_error(error);
            if hub.is_none() {
                *hub = self.resume(RETRY_START);
            }
            return Err(message);
        }
        if next.save(&self.path).is_err() {
            drop(opened);
            if running && hub.is_none() {
                *hub = self.resume(RETRY_START);
            }
            return Err("Could not save the Hub settings. Try again.");
        }
        let previous = self.saved.replace(next).filter(|_| running);
        // Both Hubs use the same title and settings files, so only one serves.
        *hub = None;
        self.closed = None;
        *hub = self.serve(opened, RETRY_START);
        if hub.is_none()
            && let Some(previous) = previous
        {
            let message = self.message.take();
            let _ = previous.save(&self.path);
            self.saved = Some(previous);
            *hub = self.resume(RETRY_START);
            self.message = message;
        } else {
            self.reset_draft();
        }
        Ok(())
    }

    fn stop(&mut self, hub: &mut Option<Hub>) -> Result<(), &'static str> {
        self.conceal();
        self.retry = None;
        // Turn off network access even when the profile cannot be written.
        *hub = None;
        if self.unreadable
            && let Ok(saved) = SavedPairing::load(&self.path)
        {
            self.saved = Some(saved);
            self.unreadable = false;
        }
        self.reset_draft();
        if let Some(saved) = self.saved.as_mut().filter(|saved| saved.enabled) {
            saved.enabled = false;
            if saved.save(&self.path).is_err() {
                saved.enabled = true;
                return Err(
                    "The Hub stopped for this run. Could not save that change. Try turning it off again.",
                );
            }
        }
        Ok(())
    }

    fn rotate_now(&mut self, hub: Option<&Hub>) {
        self.message = Some(match self.rotate(hub) {
            Ok(()) => (false, "Shared secret regenerated."),
            Err(message) => (true, message),
        });
    }

    fn rotate(&mut self, hub: Option<&Hub>) -> Result<(), &'static str> {
        let saved = self
            .saved
            .as_mut()
            .ok_or("Host the hub to set up a secret first.")?;
        let secret = new_secret().map_err(|_| "Could not generate a pairing secret.")?;
        let protected = secrets::protect(secret.as_bytes(), None)
            .map_err(|_| "Windows could not protect the pairing secret.")?;
        let previous = mem::replace(&mut saved.protected_secret, protected);
        saved.phone = 0;
        if saved.save(&self.path).is_err() {
            saved.protected_secret = previous;
            return Err("Could not save the new secret. The existing pairing is still valid.");
        }
        if let Some(hub) = hub {
            hub.replace_secret(&secret);
        }
        self.conceal();
        self.pair.pair_another(None);
        Ok(())
    }

    pub fn accepts_titles(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| saved.accept_titles)
    }

    pub(super) fn choices(&self) -> Choices {
        self.saved
            .as_ref()
            .map_or_else(Choices::default, SavedPairing::choices)
    }

    /// The secret as it is saved. It changes with the secret of the Hub.
    pub(super) fn protected_secret(&self) -> Option<&[u8]> {
        self.saved
            .as_ref()
            .map(|saved| saved.protected_secret.as_slice())
    }

    /// Where this app reaches its own Hub.
    pub(super) fn endpoint(&self, hub: &Hub) -> Option<Endpoint> {
        let secret = self.saved.as_ref()?.secret().ok()?;
        Endpoint::new(&format!("http://{}", hub.address), &secret).ok()
    }

    /// What this computer shows of its own sessions on the hosted Hub.
    pub(super) fn sessions_ui(&mut self, ui: &mut Ui) {
        let old = self.choices();
        let mut choices = old;
        note(ui, "What this computer adds to the Hub it hosts:");
        spend_row(ui, &mut choices.spend);
        note(ui, SPEND);
        lifetime_history_row(ui, &mut choices.lifetime_history);
        switch_row(ui, "Session usage", &mut choices.sessions);
        note(ui, "Send token counts for each session without its name.");
        ui.add_enabled_ui(choices.sessions, |ui| {
            switch_row(ui, "Session details", &mut choices.details);
        });
        note(
            ui,
            "Send the time, models and cost of each session, which one started it and whether it is running.",
        );
        ui.add_enabled_ui(choices.sessions, |ui| {
            switch_row(ui, "Project names", &mut choices.projects);
        });
        note(
            ui,
            "Let other devices show the tokens, models and cost of each project. Folders are never sent.",
        );
        let accepts = self.accepts_titles();
        ui.add_enabled_ui(choices.sessions && accepts, |ui| {
            if switch_row(ui, "Session titles", &mut choices.titles) {
                self.confirm_titles = choices.titles;
                choices.titles = false;
            }
        });
        note(
            ui,
            if accepts {
                "Let other devices display session titles."
            } else {
                "Title sync is not enabled on the server."
            },
        );
        self.confirm_titles &= choices.sessions && accepts;
        let destination = phrase(ui, "this Hub");
        choices.titles |= ask_for_titles(ui, &mut self.confirm_titles, destination);
        if choices != old {
            self.choose(choices);
        }
    }

    fn choose(&mut self, choices: Choices) {
        let Some(saved) = &mut self.saved else {
            return;
        };
        let old = saved.choices();
        saved.choose(choices);
        if saved.save(&self.path).is_err() {
            // An end to the sharing counts for this run even if it can't be saved.
            let both = |old, new| old && new;
            saved.choose(Choices {
                spend: both(old.spend, choices.spend),
                lifetime_history: both(old.lifetime_history, choices.lifetime_history),
                sessions: both(old.sessions, choices.sessions),
                details: both(old.details, choices.details),
                projects: both(old.projects, choices.projects),
                titles: both(old.titles, choices.titles),
            });
            self.message = Some((true, "Could not save the Hub permission. Try again."));
        }
    }

    /// The Additional sync switch for a hosted Hub.
    pub fn titles_ui(&mut self, ui: &mut Ui, hub: Option<&Hub>) {
        let mut accept = self.accepts_titles();
        if switch_row(ui, "Allow devices to sync session titles", &mut accept) {
            self.accept_titles(accept, hub);
        }
        note(
            ui,
            "Controls what this hub accepts. Each device chooses separately whether to send titles.",
        );
    }

    fn accept_titles(&mut self, accept: bool, hub: Option<&Hub>) {
        let Some(saved) = &mut self.saved else {
            return;
        };
        saved.accept_titles = accept;
        saved.share_titles &= accept;
        let stored = saved.save(&self.path).is_ok();
        if !stored {
            saved.accept_titles = !accept;
            self.message = Some((true, "Could not save the Hub permission. Try again."));
        }
        // Turning titles off takes effect even when the profile can't be written.
        if let Some(hub) = hub.filter(|_| stored || !accept) {
            hub.accept_session_titles(accept);
        }
    }

    fn changed(&self) -> bool {
        self.saved.as_ref().is_none_or(|saved| {
            self.networks != saved.networks
                || !self.networks && self.address != Some(*saved.address.ip())
                || self.port.trim() != saved.address.port().to_string()
                || self.https.trim() != saved.https
        })
    }

    /// The HTTPS address that the Hub is shared under, or empty.
    fn shared_https(&self) -> &str {
        self.saved.as_ref().map_or("", |saved| &saved.https)
    }

    /// Returns true when the Hub starts.
    pub fn ui(&mut self, ui: &mut Ui, hub: &mut Option<Hub>) -> bool {
        let mut started = false;
        let palette = Palette::workspace(ui);
        let failed = matches!(self.message, Some((true, _)));
        let color = match hub {
            Some(_) => palette.success(),
            None if failed => ui.visuals().error_fg_color,
            None => palette.secondary,
        };
        let this_pc = hub
            .as_ref()
            .is_some_and(|hub| hub.address.ip() == Ipv4Addr::LOCALHOST);
        let listening = if !self.shared_https().is_empty() {
            "Hub listening locally on port {port}"
        } else if this_pc && !self.uses_networks() {
            "Only this PC can connect"
        } else {
            "Listening on port {port}"
        };
        rows::node(ui, icons::HOST, Some(color), |ui| {
            match hub.as_ref() {
                Some(hub) => {
                    let port = hub.address.port();
                    ui.label(rows::heading(ui, fill(ui, listening, &[("port", &port)])));
                }
                None if self.message.is_none() => {
                    ui.label(rows::heading(ui, phrase(ui, "Hub stopped")));
                }
                None => {}
            }
            self.message_ui(ui);
            note(
                ui,
                "Quitting Token Monitor stops the Hub for every connected device.",
            );
        });
        rule(ui);
        started |= self.phone_ui(ui, hub);
        started |= self.advanced_ui(ui, hub);
        ui.add_space(3.0);
        if hub.is_none() || self.changed() {
            rows::actions(ui, |ui| {
                if ui.button(phrase(ui, "Save")).clicked() {
                    self.save(hub);
                    started |= hub.is_some();
                }
            });
        }
        started
    }

    /// Where the Hub can be reached, and how a phone gets there.
    fn phone_ui(&mut self, ui: &mut Ui, hub: &mut Option<Hub>) -> bool {
        // A network that joined since then is there without asking for it.
        if self.listed.elapsed() > LIST_AGAIN {
            self.look_again(hub);
        }
        let Some(running) = hub.as_ref() else {
            self.pair.close();
            return false;
        };
        let before = running.address;
        let https = self.shared_https().to_owned();
        let reach = self.reach(running);
        // A phone can come or go at any time.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let phone = self.phone(running).filter(|_| reach.is_some());
        let joined = phone.as_ref().map(|phone| phone.joined);
        if let Some(phone) = phone.filter(|phone| !self.pair.another(phone.joined)) {
            self.pair.close();
            // Several phones can be in different networks.
            let called = phone.called.filter(|_| phone.count < 2);
            let network = called.and_then(|called| match called {
                IpAddr::V4(ip) if self.in_tailscale(ip) => Some("Tailscale"),
                IpAddr::V4(ip) if ip != Ipv4Addr::LOCALHOST => Some("Home network"),
                _ => None,
            });
            let age = desktop_locale::language(ui).age(phone.at, Utc::now());
            let last = (!phone.connected).then_some(age.as_str());
            if pair_phone::phone_ui(ui, phone.count, network, last) {
                self.pair.pair_another(joined);
            }
        } else if let Some(reach) = &reach {
            if self.pair.tabs_ui(ui) {
                self.look_again(hub);
            }
            // Both ways take the same room, so nothing moves when they change.
            if self.pair.needs_height(ui, reach) {
                let room = ui.available_rect_before_wrap();
                let hidden = egui::UiBuilder::new().max_rect(room).invisible();
                let mut hidden = ui.new_child(hidden);
                self.manual_ui(&mut hidden, reach, None, 0.0);
                self.pair.set_height(hidden.min_rect().height());
            }
            let height = self.pair.height(ui, reach);
            let top = ui.next_widget_position().y;
            if self.pair.is_manual() {
                // The fields spread over the block.
                let fields = if reach.home.is_some() { 3.0 } else { 2.0 };
                let gap = (self.pair.spare(height) / fields).min(18.0);
                self.manual_ui(ui, reach, hub.as_ref(), gap);
            } else {
                let secret = || self.saved.as_ref()?.secret().ok();
                self.pair.code_ui(ui, reach, height, secret);
            }
            let used = ui.min_rect().bottom() - top;
            if used < height {
                ui.add_space(height - used);
            }
            let block = egui::Rect::from_min_max(
                egui::pos2(ui.min_rect().left(), top),
                ui.min_rect().right_bottom(),
            );
            self.pair.swipe(ui, block);
            if joined.is_some() && ui.add(rows::link(icons::PHONE, "Back")).clicked() {
                self.pair.pair_another(None);
            }
        } else if https.is_empty() {
            self.pair.close();
            ui.label(rows::heading(ui, phrase(ui, "Pair phone")));
            let allow = pair_phone::closed_ui(ui, self.uses_networks());
            if allow {
                self.host_networks(false, hub);
            }
        } else {
            // A phone can't use the name, but another computer can.
            self.pair.close();
            address_row(ui, &https);
            self.secret_ui(ui, hub.as_ref());
        }
        if https.is_empty() {
            rule(ui);
            self.networks_ui(ui, hub);
        }
        hub.as_ref().is_some_and(|hub| hub.address != before)
    }

    /// The addresses a phone can use, if there are any.
    fn reach(&self, hub: &Hub) -> Option<Reach> {
        let https = self.shared_https();
        if !https.is_empty() {
            return pair_phone::is_public(https).then(|| Reach::new(https.to_owned()));
        }
        let (mut home, mut tailscale) = (None, None);
        let own = [hub.address];
        let open = if self.uses_networks() {
            hub.more_addresses()
        } else {
            &own
        };
        for address in open {
            let SocketAddr::V4(at) = address else {
                continue;
            };
            let url = Some(format!("http://{address}"));
            if self.in_tailscale(*at.ip()) {
                tailscale = url;
            } else if *at.ip() != Ipv4Addr::LOCALHOST {
                home = url;
            }
        }
        let (main, home, lan) = match (tailscale, home) {
            (Some(main), home) => (main, home, false),
            (None, Some(main)) => (main, None, true),
            (None, None) => return None,
        };
        Some(Reach { main, home, lan })
    }

    fn in_tailscale(&self, address: Ipv4Addr) -> bool {
        let known = self.found.iter().find(|found| found.address == address);
        known.map_or_else(|| is_tailscale(address), |found| found.tailscale)
    }

    /// What a phone needs, to type it in.
    fn manual_ui(&mut self, ui: &mut Ui, reach: &Reach, hub: Option<&Hub>, gap: f32) {
        // The names of the fields in the Android app.
        let main = if reach.lan {
            "Home Wi-Fi address"
        } else if pair_phone::is_public(&reach.main) {
            "Hub address"
        } else {
            "Tailscale address"
        };
        note(ui, main);
        address_row(ui, &reach.main);
        ui.add_space(gap);
        if let Some(home) = &reach.home {
            note(ui, "Home Wi-Fi address");
            address_row(ui, home);
            ui.add_space(gap);
        }
        self.secret_ui(ui, hub);
        ui.add_space(gap);
        note(ui, "Type these into Token Monitor on your phone.");
        if reach.lan {
            note(ui, pair_phone::LAN);
        }
    }

    /// The home network and Tailscale, and whether the Hub is open there.
    fn networks_ui(&mut self, ui: &mut Ui, hub: &mut Option<Hub>) {
        let Some(running) = hub.as_ref() else {
            return;
        };
        let networks = self.uses_networks();
        let open: Vec<Ipv4Addr> = running
            .more_addresses()
            .iter()
            .chain((!networks).then_some(&running.address))
            .filter_map(|address| match address.ip() {
                std::net::IpAddr::V4(ip) if ip != Ipv4Addr::LOCALHOST => Some(ip),
                _ => None,
            })
            .collect();
        let shown = |tailscale: bool| {
            let there = |ip: &&Ipv4Addr| self.in_tailscale(**ip) == tailscale;
            if let Some(address) = open.iter().find(there) {
                return (Some(*address), State::Ready);
            }
            let found = if tailscale {
                hub_networks::tailscale(&self.found)
            } else {
                let last = self.address.filter(|_| !networks);
                hub_networks::offered(&self.found, last).map(|network| network.address)
            };
            (
                found,
                if found.is_some() {
                    State::Off
                } else {
                    State::Missing
                },
            )
        };
        let (home, home_state) = shown(false);
        let (tailscale, tailscale_state) = shown(true);
        // On networks the one at home is only closed when this computer is in another one.
        let elsewhere = networks && home_state == State::Off && self.closed.is_none();
        pair_phone::network_ui(ui, icons::HOME, "Home network", home, home_state);
        let here = elsewhere && pair_phone::use_link(ui, "Use this network");
        pair_phone::network_ui(ui, icons::GLOBE, "Tailscale", tailscale, tailscale_state);
        if let Some(message) = self.closed {
            note(ui, fill(ui, message, &[("port", &self.tried_port)]));
        }
        let one = !networks && !open.is_empty() && home.is_some() && tailscale.is_some();
        let both = one && pair_phone::use_link(ui, "Use home network and Tailscale");
        if here || both {
            self.host_networks(here, hub);
        }
    }

    /// The address, the port and a proxy, which most people never need.
    fn advanced_ui(&mut self, ui: &mut Ui, hub: &mut Option<Hub>) -> bool {
        const BOTH: &str = "Home network and Tailscale";
        let failed = hub.is_none() && matches!(self.message, Some((true, _)));
        let open = (mem::take(&mut self.show_advanced) || failed).then_some(true);
        let mut started = false;
        let detail = if self.shared_https().is_empty() {
            ""
        } else {
            "HTTPS"
        };
        rows::fold_row(ui, "Advanced", detail, open, |ui| {
            // Behind a proxy the Hub only listens on this PC, so there is nothing to choose.
            if self.https.trim().is_empty() {
                let language = desktop_locale::language(ui);
                let mut addresses: Vec<_> = self.found.iter().map(|found| found.address).collect();
                addresses.push(Ipv4Addr::LOCALHOST);
                let label = |address: Ipv4Addr| address_label(address, language);
                let selected = if self.networks {
                    phrase(ui, BOTH).to_owned()
                } else {
                    self.address.map(label).unwrap_or_default()
                };
                let names = addresses.iter().copied().map(label);
                let names = std::iter::once(phrase(ui, BOTH).to_owned()).chain(names);
                match menu(ui, "Address", &selected, names) {
                    Some(0) => {
                        self.host_networks(false, hub);
                        started = hub.is_some();
                    }
                    Some(index) => {
                        self.networks = false;
                        self.address = addresses.get(index - 1).copied();
                        self.save(hub);
                        started = hub.is_some();
                    }
                    None => {}
                }
                // Apps on this PC need these two. For a phone they are above.
                if let Some(running) = hub.as_ref()
                    && self.reach(running).is_none()
                {
                    address_row(ui, &format!("http://{}", running.address));
                    self.secret_ui(ui, hub.as_ref());
                }
            }
            rows::row(ui, "Port", None, 84.0, |ui, title| {
                let port = rows::text_edit(&mut self.port)
                    .desired_width(68.0)
                    .align(egui::Align2::RIGHT_CENTER)
                    .char_limit(5);
                ui.add(port).labelled_by(title);
            });
            let https = rows::text_edit(&mut self.https).char_limit(512);
            rows::hint_field(ui, "HTTPS reverse proxy", "https://hub.example.com", https);
            note(
                ui,
                "Enter the HTTPS address of a reverse proxy on this computer. Forward it to the Hub’s local port. Leave this blank for direct LAN access.",
            );
            if self.https.trim().is_empty() {
                note(
                    ui,
                    "Windows may prompt to allow incoming connections the first time.",
                );
            }
        });
        started
    }

    pub fn message_ui(&self, ui: &mut Ui) {
        if let Some((error, message)) = &self.message {
            let port = [("port", &self.tried_port as &dyn std::fmt::Display)];
            let text = RichText::new(fill(ui, message, &port));
            ui.label(if *error {
                text.color(if ui.visuals().dark_mode {
                    Color32::LIGHT_RED
                } else {
                    ui.visuals().error_fg_color
                })
            } else {
                text
            });
        }
    }

    fn secret_ui(&mut self, ui: &mut Ui, hub: Option<&Hub>) {
        let Some(saved) = &self.saved else {
            return;
        };
        note(ui, "Hub secret");
        ui.horizontal(|ui| {
            let secret = self.revealed_secret.as_ref();
            let secret = secret.map_or("••••••••", |secret| secret.as_str());
            let buttons = 3.0 * (28.0 + ui.spacing().item_spacing.x);
            rows::value(ui, secret, (ui.available_width() - buttons).max(60.0));
            let mut button = |icon, label| {
                let button = rows::field_button(ui, icon, label);
                button.on_hover_text(phrase(ui, label)).clicked()
            };
            let shown = self.revealed_secret.is_some();
            let toggle = if shown {
                button(icons::HIDE, "Hide")
            } else {
                button(icons::SHOW, "Show")
            };
            let copy = button(icons::COPY, "Copy secret");
            let regenerate = button(icons::RESET, "Regenerate");
            if toggle && shown {
                self.revealed_secret = None;
            } else if toggle || copy {
                match saved.secret() {
                    Ok(secret) if copy => {
                        if secret_clipboard::copy(ui.ctx(), &secret).is_err() {
                            self.message = Some((true, "Could not copy the secret. Try again."));
                        }
                    }
                    Ok(secret) => self.revealed_secret = Some(secret),
                    Err(_) => {
                        self.message = Some((true, UNREADABLE_SECRET));
                    }
                }
            }
            if regenerate {
                self.revealed_secret = None;
                self.confirm_reset = true;
            }
        });
        if self.confirm_reset {
            ui.label(phrase(
                ui,
                "A new secret disconnects paired devices. Pair them again with it.",
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.button(phrase(ui, "Regenerate secret")).clicked() {
                    if Gate::is_open() {
                        self.rotate_now(hub);
                    } else {
                        self.waiting = Some(Waiting::Rotate);
                    }
                }
                if ui.button(phrase(ui, "Cancel")).clicked() {
                    self.confirm_reset = false;
                }
            });
        }
    }
}

const UNREADABLE_SECRET: &str = "Windows could not read this secret. Regenerate it to pair again.";

/// Opens the stream of a Hub with the name of the Android app.
fn read_as_phone(at: SocketAddr, secret: &str, label: &str) -> io::Result<std::net::TcpStream> {
    let mut stream = std::net::TcpStream::connect(at)?;
    write!(
        stream,
        "GET /api/stats/stream HTTP/1.1\r\nHost: {at}\r\nUser-Agent: Token-Monitor-Android/0\r\nx-token-monitor-phone: {label}\r\nAuthorization: Bearer {secret}\r\n\r\n"
    )?;
    Ok(stream)
}

/// An address with a button to copy it.
fn address_row(ui: &mut Ui, url: &str) {
    ui.horizontal(|ui| {
        let button = 28.0 + ui.spacing().item_spacing.x;
        rows::value(ui, url, (ui.available_width() - button).max(60.0));
        let copy = rows::field_button(ui, icons::COPY, "Copy");
        let label = fill(ui, "Copy {url}", &[("url", &url)]);
        if copy.on_hover_text(label).clicked() {
            ui.ctx().copy_text(url.to_owned());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::system;
    use super::*;
    use std::fs;

    struct Profile(PathBuf);

    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("android-sync.json"));
            let _ = fs::remove_file(self.0.join("android-sync.tmp"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    /// A second loopback address stands in for a LAN one. A Mac only has the first.
    fn second_address() -> Ipv4Addr {
        let own = system::addresses().unwrap_or_default();
        let own = own.into_iter().find(|address| !address.is_loopback());
        own.filter(|_| cfg!(target_os = "macos"))
            .unwrap_or(Ipv4Addr::new(127, 0, 0, 2))
    }

    #[test]
    fn pairing_survives_restart_and_persists_only_a_protected_secret() {
        let profile = profile();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        assert!(hub.is_none());
        assert!(!sync.path.exists());

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        sync.port = port.to_string();
        sync.address = Some(Ipv4Addr::LOCALHOST);
        sync.start(&mut hub).unwrap();
        let secret = sync.saved.as_ref().unwrap().secret().unwrap();
        assert_eq!(secret.len(), 26);
        let stored = fs::read_to_string(&sync.path).unwrap();
        assert!(!stored.contains(secret.as_str()));
        drop(hub);

        let (mut reopened, mut hub) = AndroidSync::open(&profile.0);
        assert_eq!(hub.as_ref().unwrap().address.port(), port);
        assert_eq!(reopened.saved.as_ref().unwrap().secret().unwrap(), secret);
        reopened.rotate(hub.as_ref()).unwrap();
        let replacement = reopened.saved.as_ref().unwrap().secret().unwrap();
        assert_ne!(replacement, secret);
        reopened.stop(&mut hub).unwrap();
        let (disabled, hub) = AndroidSync::open(&profile.0);
        assert!(hub.is_none());
        assert_eq!(
            disabled.saved.as_ref().unwrap().secret().unwrap(),
            replacement
        );
    }

    fn profile() -> Profile {
        let name = format!("token-monitor-{}", new_secret().unwrap().as_str());
        let profile = Profile(std::env::temp_dir().join(name));
        fs::create_dir(&profile.0).unwrap();
        profile
    }

    #[test]
    fn hosting_starts_on_this_pc_and_reports_a_port_in_use() {
        use crate::desktop_look::rows::drawn;

        let profile = profile();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        assert!(!sync.enabled() && !sync.accepts_titles());
        assert_eq!(sync.port, "17324");

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        sync.benchmark_host(port, &mut hub);
        // The method stays chosen, so Save can try again once the port is free.
        assert!(sync.enabled() && hub.is_none());
        let labels = drawn(|ui| {
            sync.ui(ui, &mut hub);
        });
        let busy = format!("Port {port} already in use. Choose another port.");
        assert!(labels.contains_key(&busy), "{labels:?}");
        assert!(labels["Save"]);

        drop(listener);
        sync.host(&mut hub);
        assert!(hub.as_ref().unwrap().address.ip().is_loopback());
        let secret = sync.saved.as_ref().unwrap().secret().unwrap();
        let labels = drawn(|ui| {
            sync.ui(ui, &mut hub);
        });
        assert!(labels.contains_key("Only this PC can connect"));
        assert!(labels["Allow my phone to connect"] && !labels.contains_key("QR code"));
        assert!(!labels.contains_key("Save"));
        assert!(!labels.contains_key(secret.as_str()));
        sync.turn_off(&mut hub);
        assert!(hub.is_none() && !sync.enabled());
        assert!(!AndroidSync::open(&profile.0).0.enabled());
    }

    fn free_port() -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    #[test]
    fn what_the_own_hub_shows_of_this_computer_starts_off() {
        let profile = profile();
        let mut saved = pairing(false, Ipv4Addr::LOCALHOST, DEFAULT_PORT);
        saved.accept_titles = true;
        // A file from before has none of them.
        let mut file = serde_json::to_value(&saved).unwrap();
        let fields = [
            "share_spend",
            "share_lifetime_history",
            "share_sessions",
            "share_details",
            "share_projects",
        ];
        for field in fields {
            file.as_object_mut().unwrap().remove(field);
        }
        fs::write(profile.0.join("android-sync.json"), file.to_string()).unwrap();
        let (mut sync, _) = AndroidSync::open(&profile.0);
        assert!(sync.accepts_titles());
        assert_eq!(sync.choices(), Choices::default());
        let labels = rows::drawn(|ui| sync.sessions_ui(ui));
        assert!(labels["Session usage"]);
        assert!(labels["Lifetime usage history"]);
        assert!(!labels["Session details"] && !labels["Project names"]);

        let all = Choices {
            spend: true,
            lifetime_history: true,
            sessions: true,
            details: true,
            projects: true,
            titles: true,
        };
        sync.choose(all);
        assert_eq!(AndroidSync::open(&profile.0).0.choices(), all);
        let labels = rows::drawn(|ui| sync.sessions_ui(ui));
        assert!(labels["Session details"] && labels["Project names"]);
        assert!(labels["Session titles"]);
        // A Hub that takes no titles has none of this computer, also when it takes them again.
        sync.accept_titles(false, None);
        assert!(!sync.choices().titles);
        assert!(!rows::drawn(|ui| sync.sessions_ui(ui))["Session titles"]);
        sync.accept_titles(true, None);
        assert!(!sync.choices().titles);
        sync.choose(all);
        // Turning them on asks first.
        sync.confirm_titles = true;
        let labels = rows::drawn(|ui| sync.sessions_ui(ui));
        assert!(labels["Enable title sync"]);
        // Without the sessions, their details and projects are off as well.
        sync.choose(Choices {
            sessions: false,
            ..all
        });
        assert_eq!(
            AndroidSync::open(&profile.0).0.choices(),
            Choices {
                spend: true,
                lifetime_history: true,
                ..Choices::default()
            }
        );
    }

    fn pairing(enabled: bool, ip: Ipv4Addr, port: u16) -> SavedPairing {
        SavedPairing {
            version: SETTINGS_VERSION,
            enabled,
            address: SocketAddrV4::new(ip, port),
            protected_secret: secrets::protect(new_secret().unwrap().as_bytes(), None).unwrap(),
            accept_titles: false,
            share_spend: false,
            share_lifetime_history: false,
            share_sessions: false,
            share_details: false,
            share_projects: false,
            share_titles: false,
            networks: false,
            router: String::new(),
            phone: 0,
            https: String::new(),
        }
    }

    #[test]
    fn choosing_host_never_reopens_a_wider_address_and_a_blank_port_is_forgotten() {
        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let wider = second_address();
        let port = free_port();
        pairing(false, wider, port).save(&path).unwrap();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        assert!(hub.is_none() && sync.address == Some(wider));
        let secret = sync.saved.as_ref().unwrap().secret().unwrap();

        sync.host(&mut hub);
        let this_pc = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        assert_eq!(hub.as_ref().unwrap().address, this_pc.into());
        assert_eq!(SavedPairing::load(&path).unwrap().address, this_pc);

        // Save in the panel is what widens it, and a restart keeps that choice.
        sync.address = Some(wider);
        sync.save(&mut hub);
        let saved = SocketAddrV4::new(wider, port).into();
        assert_eq!(hub.as_ref().unwrap().address, saved);
        drop(hub);
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        assert_eq!(hub.as_ref().unwrap().address, saved);

        sync.port.clear();
        sync.address = None;
        sync.turn_off(&mut hub);
        assert!(hub.is_none() && !sync.changed());
        sync.host(&mut hub);
        assert_eq!(hub.as_ref().unwrap().address, this_pc.into());
        let kept = sync.saved.as_ref().unwrap().secret().unwrap();
        assert_eq!(*kept, *secret);
    }

    #[test]
    fn an_https_address_has_only_a_host_and_a_port() {
        for (typed, expected) in [
            ("", ""),
            ("  ", ""),
            (
                "https://hub.example.ts.net/",
                "https://hub.example.ts.net:443",
            ),
            (" HTTPS://EXAMPLE.com:8443/ ", "https://example.com:8443"),
            ("https://[fd00::1]:9", "https://[fd00::1]:9"),
        ] {
            assert_eq!(https_address(typed).unwrap(), expected);
        }
        for typed in [
            "http://hub.example.com",
            "hub.example.com",
            "https:hub.example.com",
            "https://",
            "https:///",
            "https://hub.example.com/api",
            "https://hub.example.com//",
            "https://name:hunter2@hub.example.com",
            "https://hub.example.com?",
            "https://hub.example.com?secret=hunter2",
            "https://hub.example.com#hunter2",
            "https://hub.example.com:0",
            "https://hub.example.com:65536",
            "https://hub.example.com\\",
            "https://hub.exa mple.com",
            "httpsé//hub.example.com",
        ] {
            let message = https_address(typed).unwrap_err();
            assert!(!message.contains("hunter2") && !message.contains("example"));
        }
    }

    #[test]
    fn a_hub_behind_a_proxy_listens_on_this_pc_and_shares_only_its_https_address() {
        use crate::desktop_look::rows::drawn;

        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let wider = second_address();
        let port = free_port();
        pairing(true, wider, port).save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("https"));
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        assert_eq!(hub.as_ref().unwrap().address.ip(), wider);
        let secret = sync.saved.as_ref().unwrap().secret().unwrap();
        let shown = |sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            let labels = drawn(|ui| {
                sync.ui(ui, hub);
            });
            assert!(!labels.contains_key(secret.as_str()));
            labels
        };
        let lan = format!("http://{wider}:{port}");
        let labels = shown(&mut sync, &mut hub);
        assert!(labels.contains_key(&format!("Listening on port {port}")));
        assert!(labels["QR code"] && labels["Show code"] && !labels.contains_key(&lan));
        let manual = |sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            rows::clicked(Some("Manual entry"), |ui| {
                sync.ui(ui, hub);
            });
            shown(sync, hub)
        };
        assert!(manual(&mut sync, &mut hub).contains_key(&lan));

        // What can't be used is refused and leaves the running Hub as it is.
        sync.https = "https://hub.example.com/hunter2".to_owned();
        sync.save(&mut hub);
        assert_eq!(hub.as_ref().unwrap().address.ip(), wider);
        assert!(SavedPairing::load(&path).unwrap().https.is_empty());

        sync.https = "https://hub.example.com".to_owned();
        sync.save(&mut hub);
        let this_pc = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        assert_eq!(hub.as_ref().unwrap().address, this_pc.into());
        assert!(sync.message.is_none() && !sync.changed());
        let labels = shown(&mut sync, &mut hub);
        assert!(labels.contains_key("https://hub.example.com:443"));
        assert!(!labels.contains_key("Home network") && !labels.contains_key("Address"));
        assert!(
            !labels.keys().any(|label| label.contains("http://")),
            "{labels:?}"
        );
        // Another name for the same Hub doesn't disconnect anybody.
        sync.https = "https://other.example.com:8443".to_owned();
        sync.save(&mut hub);
        assert!(sync.message.is_none());
        drop(hub);
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        assert_eq!(hub.as_ref().unwrap().address, this_pc.into());
        assert_eq!(sync.https, "https://other.example.com:8443");

        // Without the proxy the Hub stays on this PC until an address is chosen.
        sync.https.clear();
        sync.save(&mut hub);
        assert_eq!(hub.as_ref().unwrap().address, this_pc.into());
        assert!(!fs::read_to_string(&path).unwrap().contains("example"));
    }

    thread_local! {
        static NETWORKS: std::cell::RefCell<Vec<Network>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Other loopback addresses stand for the networks here too.
    #[test]
    #[cfg(not(target_os = "macos"))]
    fn the_page_shows_the_phone_that_has_the_hub() {
        use crate::desktop_look::rows::{clicked, drawn};
        use crate::usage::Snapshot;

        let ctx = egui::Context::default();
        let profile = profile();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        sync.benchmark_networks();
        sync.benchmark_host(free_port(), &mut hub);
        sync.host_networks(false, &mut hub);
        let publish = |hub: &Option<Hub>| {
            let snapshot = Snapshot {
                day: chrono::Local::now().date_naive(),
                total: 0,
                tools: std::collections::BTreeMap::new(),
                sessions: Vec::new(),
            };
            let hub = hub.as_ref().unwrap();
            hub.publish_and_wait(&snapshot, Utc::now(), false);
        };
        publish(&hub);
        let secret = |sync: &AndroidSync| sync.saved.as_ref().unwrap().secret().unwrap();
        let reads = |hub: &Option<Hub>, last, secret: &str| {
            let port = hub.as_ref().unwrap().address.port();
            let at = SocketAddr::from(([127, 0, 0, last], port));
            let mut stream = read_as_phone(at, secret, "").unwrap();
            let mut start = [0; 12];
            stream.read_exact(&mut start).unwrap();
            (stream, start)
        };
        let shown = |sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            drawn(|ui| {
                sync.ui(ui, hub);
            })
        };
        let click = |name: &str, sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            clicked(Some(name), |ui| {
                sync.ui(ui, hub);
            });
        };

        // Only the right secret makes a phone.
        let (_, refused) = reads(&hub, 3, "wrong");
        assert_eq!(&refused, b"HTTP/1.1 401");
        assert!(shown(&mut sync, &mut hub)["QR code"]);
        let (stream, accepted) = reads(&hub, 3, &secret(&sync));
        assert_eq!(&accepted, b"HTTP/1.1 200");
        let labels = shown(&mut sync, &mut hub);
        assert!(labels["Phone connected"] && !labels.contains_key("QR code"));
        let phone = hub.as_ref().unwrap().phone().unwrap();
        assert_eq!(phone.called, Some(Ipv4Addr::new(127, 0, 0, 3).into()));
        assert!(phone.connected && phone.joined == 1);

        // One phone in two networks is still one, and another one counts.
        drop(stream);
        let at = |last| SocketAddr::from(([127, 0, 0, last], hub.as_ref().unwrap().address.port()));
        let read = |last, label: char| {
            let label = label.to_string().repeat(32);
            let mut stream = read_as_phone(at(last), &secret(&sync), &label).unwrap();
            stream.read_exact(&mut [0; 12]).unwrap();
            stream
        };
        let count = || hub.as_ref().unwrap().phone().unwrap().count;
        let mut streams = vec![read(2, 'a'), read(3, 'a')];
        while count() != 1 {
            std::thread::sleep(Duration::from_millis(10));
        }
        streams.push(read(3, 'b'));
        assert_eq!(count(), 2);
        // Without a proper label it is some other phone.
        streams.push(read(3, 'X'));
        assert_eq!(count(), 3);
        assert!(shown(&mut sync, &mut hub)["3 phones connected"]);
        drop(streams);
        while hub.as_ref().unwrap().phone().unwrap().connected {
            std::thread::sleep(Duration::from_millis(10));
        }
        let (stream, _) = reads(&hub, 3, &secret(&sync));

        click("Pair another phone", &mut sync, &mut hub);
        assert!(shown(&mut sync, &mut hub)["QR code"]);
        click("Back", &mut sync, &mut hub);
        assert!(shown(&mut sync, &mut hub)["Phone connected"]);

        // The time stays for the next start, and nothing about the phone itself.
        assert!(!sync.poll(&ctx, &mut hub));
        drop(stream);
        while hub.as_ref().unwrap().phone().unwrap().connected {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(shown(&mut sync, &mut hub)["Phone last seen just now"]);
        drop((sync, hub));
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        sync.benchmark_networks();
        sync.follow_networks(&mut hub);
        assert!(shown(&mut sync, &mut hub)["Phone last seen just now"]);

        // A new secret ends every pairing, also of a phone that is reading.
        publish(&hub);
        let (_stream, accepted) = reads(&hub, 2, &secret(&sync));
        assert_eq!(&accepted, b"HTTP/1.1 200");
        assert!(shown(&mut sync, &mut hub)["Phone connected"]);
        sync.rotate(hub.as_ref()).unwrap();
        assert!(hub.as_ref().unwrap().phone().is_none() && !sync.poll(&ctx, &mut hub));
        assert!(shown(&mut sync, &mut hub)["QR code"]);
        let saved = fs::read_to_string(profile.0.join("android-sync.json")).unwrap();
        assert!(!saved.contains("\"phone\""));

        // A phone that is reading doesn't stay when only this PC may.
        let (mut stream, accepted) = reads(&hub, 3, &secret(&sync));
        assert_eq!(&accepted, b"HTTP/1.1 200");
        sync.host(&mut hub);
        assert!(hub.as_ref().unwrap().more_addresses().is_empty());
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        // Windows can report the end as a reset.
        let ended = stream.read_to_end(&mut Vec::new());
        let waited = |error: &io::Error| {
            matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            )
        };
        assert!(!ended.as_ref().is_err_and(waited), "{ended:?}");
    }

    /// Other loopback addresses stand for the networks. A Mac only has the first.
    #[test]
    #[cfg(not(target_os = "macos"))]
    fn a_hub_on_networks_follows_the_one_at_home_and_keeps_out_of_others() {
        use crate::desktop_look::rows::{clicked, drawn};

        let network = |last, router: Option<&str>| Network {
            address: Ipv4Addr::new(127, 0, 0, last),
            tailscale: router.is_none(),
            router: router.map(str::to_owned),
        };
        let tailscale = || network(3, None);
        let join = |networks: Vec<Network>| NETWORKS.set(networks);
        let open = |sync_path: &Path| {
            let (mut sync, hub) = AndroidSync::open(sync_path);
            drop(hub);
            sync.find = || NETWORKS.with_borrow(Clone::clone);
            let hub = sync.resume(RETRY_START);
            (sync, hub)
        };
        let ctx = egui::Context::default();
        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let port = free_port();
        let at = |last| SocketAddr::from(([127, 0, 0, last], port));
        let answers = |last| std::net::TcpStream::connect(at(last)).is_ok();
        let more = |hub: &Option<Hub>| {
            let mut more = hub.as_ref().unwrap().more_addresses().to_vec();
            more.sort_unstable();
            more
        };
        let look = |sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            sync.listed = Instant::now().checked_sub(LOOK_AGAIN).unwrap();
            assert!(!sync.poll(&ctx, hub));
        };
        let click = |name: &str, sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            clicked(Some(name), |ui| {
                sync.ui(ui, hub);
            });
        };

        join(vec![tailscale(), network(2, Some("home"))]);
        let (mut sync, mut hub) = open(&profile.0);
        sync.benchmark_host(port, &mut hub);
        assert!(more(&hub).is_empty() && !answers(2) && !answers(3));
        assert!(!fs::read_to_string(&path).unwrap().contains("networks"));
        let secret = sync.saved.as_ref().unwrap().secret().unwrap();
        click("Allow my phone to connect", &mut sync, &mut hub);
        assert_eq!(more(&hub), [at(2), at(3)]);
        assert_eq!(hub.as_ref().unwrap().address, at(1));
        assert!(answers(1) && answers(2) && answers(3));
        let reach = sync.reach(hub.as_ref().unwrap()).unwrap();
        assert_eq!(reach.main, format!("http://{}", at(3)));
        assert_eq!(reach.home, Some(format!("http://{}", at(2))));
        let saved = SavedPairing::load(&path).unwrap();
        assert!(saved.networks && saved.router == "home");
        // What an earlier version opens.
        assert_eq!(SocketAddr::from(saved.address), at(2));
        assert_eq!(*saved.secret().unwrap(), *secret);

        // The router gives this computer another address while the page is open. The page lists
        // the networks more often than the Hub looks at them.
        let draw = |sync: &mut AndroidSync, hub: &mut Option<Hub>| {
            sync.listed = Instant::now()
                .checked_sub(LIST_AGAIN + Duration::from_secs(1))
                .unwrap();
            drawn(|ui| {
                sync.ui(ui, hub);
            });
            assert!(!sync.poll(&ctx, hub));
        };
        join(vec![tailscale(), network(4, Some("home"))]);
        draw(&mut sync, &mut hub);
        assert_eq!(more(&hub), [at(3), at(4)]);
        assert!(answers(4) && !answers(2));
        join(vec![tailscale(), network(2, Some("home"))]);
        draw(&mut sync, &mut hub);
        assert_eq!(more(&hub), [at(2), at(3)]);

        // It does so without the page too.
        join(vec![tailscale(), network(4, Some("home"))]);
        look(&mut sync, &mut hub);
        assert_eq!(more(&hub), [at(3), at(4)]);
        assert!(answers(4) && !sync.changed());
        let saved = || SavedPairing::load(&path).unwrap();
        assert_eq!(SocketAddr::from(saved().address), at(4));

        // The same address somewhere else stays closed until it is chosen, also after a restart.
        join(vec![network(4, Some("café"))]);
        look(&mut sync, &mut hub);
        assert!(more(&hub).is_empty());
        drop(hub);
        let (mut sync, mut hub) = open(&profile.0);
        assert!(hub.is_some() && more(&hub).is_empty() && !answers(4));
        let labels = drawn(|ui| {
            sync.ui(ui, &mut hub);
        });
        assert!(labels["Use this network"] && !labels.contains_key("QR code"));
        // Another port doesn't choose it either.
        sync.port = free_port().to_string();
        sync.save(&mut hub);
        assert!(more(&hub).is_empty() && saved().router == "home");
        sync.port = port.to_string();
        sync.save(&mut hub);
        click("Use this network", &mut sync, &mut hub);
        assert_eq!(more(&hub), [at(4)]);
        assert_eq!(saved().router, "café");

        // The Hub goes on without any network, and opens what comes back.
        join(Vec::new());
        look(&mut sync, &mut hub);
        assert!(more(&hub).is_empty() && answers(1));
        join(vec![tailscale(), network(2, Some("café"))]);
        look(&mut sync, &mut hub);
        assert_eq!(more(&hub), [at(2), at(3)]);

        // One address of the two can also be the only one, and the other way around.
        sync.networks = false;
        sync.address = Some(Ipv4Addr::new(127, 0, 0, 2));
        sync.save(&mut hub);
        assert_eq!(hub.as_ref().unwrap().address, at(2));
        assert!(more(&hub).is_empty() && !answers(3) && sync.message.is_none());
        sync.host_networks(false, &mut hub);
        assert_eq!(hub.as_ref().unwrap().address, at(1));
        assert_eq!(more(&hub), [at(2), at(3)]);
        sync.host(&mut hub);
        assert!(more(&hub).is_empty() && !saved().networks);

        // A port that is taken in one network leaves the other one.
        while answers(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let taken = TcpListener::bind(at(2)).unwrap();
        sync.host_networks(false, &mut hub);
        assert_eq!(more(&hub), [at(3)]);
        assert!(sync.closed.unwrap().contains("already in use"));
        drop(taken);
        look(&mut sync, &mut hub);
        assert!(more(&hub) == [at(2), at(3)] && sync.closed.is_none());
    }

    #[test]
    fn a_damaged_https_address_never_opens_the_plain_port() {
        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let mut saved = pairing(true, Ipv4Addr::new(127, 0, 0, 2), free_port());
        // The bind address never counts beside an HTTPS address, also in an edited file.
        saved.https = "https://hub.example.com".to_owned();
        saved.save(&path).unwrap();
        let (_, hub) = AndroidSync::open(&profile.0);
        assert!(hub.as_ref().unwrap().address.ip() == Ipv4Addr::LOCALHOST);
        drop(hub);
        saved.https = "http://hub.example.com".to_owned();
        saved.save(&path).unwrap();
        let (sync, hub) = AndroidSync::open(&profile.0);
        assert!(hub.is_none() && sync.enabled() && sync.retry.is_none());
        assert!(sync.message.unwrap().1.contains("did not start"));
    }

    #[test]
    fn a_running_hub_survives_a_taken_address_and_moves_on_the_same_port() {
        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        let port = free_port();
        sync.benchmark_host(port, &mut hub);
        let first = hub.as_ref().unwrap().address;
        let answers = |address| std::net::TcpStream::connect(address).is_ok();
        assert!(answers(first));

        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy = taken.local_addr().unwrap().port();
        let same_port = TcpListener::bind((second_address(), port)).unwrap();
        for (ip, port) in [(Ipv4Addr::LOCALHOST, busy), (second_address(), port)] {
            sync.address = Some(ip);
            sync.port = port.to_string();
            sync.save(&mut hub);
            assert_eq!(hub.as_ref().unwrap().address, first);
            assert!(answers(first));
            assert_eq!(
                SocketAddr::from(SavedPairing::load(&path).unwrap().address),
                first
            );
            let message = "Port {port} already in use. Choose another port.";
            assert_eq!(sync.message, Some((true, message)));
            assert_eq!(sync.tried_port, port);
        }
        drop((taken, same_port));

        sync.save(&mut hub);
        let moved = hub.as_ref().unwrap().address;
        assert_eq!(moved, (second_address(), port).into());
        assert!(answers(moved) && !answers(first) && sync.message.is_none());
    }

    #[test]
    fn settings_in_use_at_startup_keep_their_secret_and_damaged_ones_are_set_aside() {
        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let port = free_port();
        let original = pairing(true, Ipv4Addr::LOCALHOST, port);
        original.save(&path).unwrap();
        let lock = || crate::platform::testing::shut(&path);
        let locked = lock();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        sync.host(&mut hub);
        assert!(hub.is_none() && !sync.enabled());
        assert_eq!(sync.message, Some((true, LOCKED)));
        drop(locked);
        sync.host(&mut hub);
        assert!(hub.is_some());
        assert_eq!(
            sync.saved.as_ref().unwrap().protected_secret,
            original.protected_secret
        );
        drop(hub);

        // Choosing another method also reaches settings that were in use.
        let locked = lock();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        drop(locked);
        sync.turn_off(&mut hub);
        let saved = SavedPairing::load(&path).unwrap();
        assert!(!saved.enabled && saved.protected_secret == original.protected_secret);

        fs::write(&path, "{").unwrap();
        let (mut sync, mut hub) = AndroidSync::open(&profile.0);
        sync.turn_off(&mut hub);
        assert_eq!(fs::read(&path).unwrap(), b"{");
        sync.recover().unwrap();
        assert!(sync.saved.is_none() && !path.exists());
        let kept = profile.0.join("android-sync.unreadable-1.json");
        assert_eq!(fs::read(&kept).unwrap(), b"{");
        fs::remove_file(kept).unwrap();
    }

    #[test]
    fn title_permission_starts_off_for_older_files_and_survives_a_restart() {
        let profile = profile();
        let path = profile.0.join("android-sync.json");
        let secret = secrets::protect(new_secret().unwrap().as_bytes(), None).unwrap();
        let older = serde_json::json!({
            "version": 1, "enabled": false, "address": "127.0.0.1:17324",
            "protected_secret": secret,
        });
        fs::write(&path, older.to_string()).unwrap();
        let (mut sync, _) = AndroidSync::open(&profile.0);
        assert!(sync.saved.is_some() && !sync.accepts_titles());
        sync.accept_titles(true, None);
        assert!(AndroidSync::open(&profile.0).0.accepts_titles());
        sync.accept_titles(false, None);
        assert!(!AndroidSync::open(&profile.0).0.accepts_titles());
    }

    #[test]
    fn saved_pairing_waits_for_its_address_until_it_changes_or_is_turned_off() {
        let profile = profile();
        let taken = system::addresses().unwrap();
        let missing = (1..255)
            .map(|last| Ipv4Addr::new(100, 127, 254, last))
            .find(|address| !taken.contains(address))
            .unwrap();
        pairing(true, missing, DEFAULT_PORT)
            .save(&profile.0.join("android-sync.json"))
            .unwrap();
        let ctx = egui::Context::default();
        let open = || {
            let (sync, hub) = AndroidSync::open(&profile.0);
            assert!(hub.is_none());
            assert_eq!(sync.retry.unwrap().1, RETRY_START);
            sync
        };
        let now = || Some((Instant::now(), RETRY_MAX));

        let mut sync = open();
        let first = sync.retry;
        assert!(!sync.poll(&ctx, &mut None));
        assert_eq!(sync.retry, first);
        sync.retry = Some((Instant::now(), RETRY_START));
        assert!(!sync.poll(&ctx, &mut None));
        assert_eq!(sync.retry.unwrap().1, RETRY_START * 2);
        sync.retry = now();
        assert!(!sync.poll(&ctx, &mut None));
        assert_eq!(sync.retry.unwrap().1, RETRY_MAX);

        sync.port = "17325".to_owned();
        sync.retry = now();
        assert!(!sync.poll(&ctx, &mut None));
        assert!(sync.retry.is_none());

        // Loopback stands in for the saved address once the network is up.
        let mut sync = open();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        sync.address = Some(Ipv4Addr::LOCALHOST);
        sync.port = address.port().to_string();
        sync.saved.as_mut().unwrap().address =
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, address.port());
        sync.retry = now();
        let mut hub = None;
        assert!(sync.poll(&ctx, &mut hub));
        assert_eq!(hub.as_ref().unwrap().address, address);
        assert!(sync.retry.is_none() && sync.message.is_none());
        assert!(!sync.poll(&ctx, &mut hub));

        let mut sync = open();
        sync.stop(&mut None).unwrap();
        assert!(sync.retry.is_none());
        let (sync, hub) = AndroidSync::open(&profile.0);
        assert!(hub.is_none() && sync.retry.is_none());
    }
}

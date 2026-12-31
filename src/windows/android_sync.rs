use super::appearance::Palette;
use super::hub_receiver::{SPEND, lifetime_history_row, spend_row};
use super::keyring_gate::Gate;
use super::own_hub::Choices;
use super::pair_phone::{self, PairPhone};
use super::secret_clipboard;
use super::system;
use crate::desktop_locale::{self, Language, fill, phrase};
use crate::desktop_look::rows::{self, menu, note, rule, switch_row};
use crate::desktop_look::{Look, icons};
use crate::hub::{self, Hub, HubSettings};
use crate::hub_client::Endpoint;
use crate::profile_json;
use crate::secrets;
use eframe::egui::{self, Color32, RichText, Ui};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{mem, str};
use zeroize::Zeroizing;

const SETTINGS_VERSION: u8 = 1;
const DEFAULT_PORT: u16 = 17324;
const MAX_SETTINGS_BYTES: u64 = 16 * 1024;
const RETRY_START: Duration = Duration::from_secs(5);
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
        }
    }

    fn choose(&mut self, choices: Choices) {
        self.share_spend = choices.spend;
        self.share_lifetime_history = choices.lifetime_history;
        self.share_sessions = choices.sessions;
        self.share_details = choices.sessions && choices.details;
        self.share_projects = choices.sessions && choices.projects;
    }

    fn secret(&self) -> io::Result<Zeroizing<String>> {
        let bytes = Zeroizing::new(secrets::unprotect(&self.protected_secret, None)?);
        if bytes.len() != 26 || !bytes.iter().all(|byte| SECRET_ALPHABET.contains(byte)) {
            return Err(invalid_settings());
        }
        let secret = str::from_utf8(&bytes).map_err(|_| invalid_settings())?;
        Ok(Zeroizing::new(secret.to_owned()))
    }

    /// Opens the address without serving it, so a Hub that is running can stay
    /// up until this succeeds.
    fn listen(&self, profile: &Path) -> io::Result<(TcpListener, HubSettings)> {
        // A damaged HTTPS address must not open the plain HTTP port to the network instead.
        let https = https_address(&self.https)
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        let mut address = self.address;
        if !https.is_empty() {
            address.set_ip(Ipv4Addr::LOCALHOST);
        }
        let settings = HubSettings::new(&address.to_string(), self.secret()?.to_string())?
            .in_profile(profile)
            .with_session_titles(self.accept_titles);
        Ok((settings.listen()?, settings))
    }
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

fn is_tailscale(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    first == 100 && (64..128).contains(&second)
}

fn local_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut addresses = system::addresses()?;
    addresses.retain(|address| !address.is_loopback() && hub::allowed_bind(*address));
    addresses.sort_unstable_by_key(|address| (!is_tailscale(*address), *address));
    addresses.dedup();
    Ok(addresses)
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
        io::ErrorKind::AddrNotAvailable => {
            "That address is unavailable. Refresh and choose a current address."
        }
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
    port: String,
    /// The HTTPS address in the panel.
    https: String,
    /// Opens the HTTPS section once, after an address was saved in it.
    show_https: bool,
    addresses: Vec<Ipv4Addr>,
    addresses_unavailable: bool,
    message: Option<(bool, &'static str)>,
    /// The port a message is about.
    tried_port: u16,
    retry: Option<(Instant, Duration)>,
    revealed_secret: Option<Zeroizing<String>>,
    confirm_reset: bool,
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
            port: String::new(),
            https: String::new(),
            show_https: false,
            addresses: Vec::new(),
            addresses_unavailable: false,
            message: message.map(|message| (true, message)),
            tried_port: 0,
            retry: None,
            revealed_secret: None,
            confirm_reset: false,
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
        self.port = saved
            .map_or(DEFAULT_PORT, |address| address.port())
            .to_string();
        let https = self.saved.as_ref().map(|saved| saved.https.clone());
        self.https = https.unwrap_or_default();
        self.show_https = !self.https.is_empty();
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
                Some(hub)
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

    fn profile(&self) -> &Path {
        self.path.parent().unwrap_or_else(|| Path::new("."))
    }

    pub fn refresh_addresses(&mut self) {
        let addresses = local_addresses();
        self.addresses_unavailable = addresses.is_err();
        self.addresses = addresses.unwrap_or_default();
        self.addresses.push(Ipv4Addr::LOCALHOST);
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

    /// Turns hosting on for this PC only. Any other address needs Save in the
    /// panel, even if an earlier session used it.
    pub fn host(&mut self, hub: &mut Option<Hub>) {
        if let Err(message) = self.recover() {
            self.message = Some((true, message));
            return;
        }
        self.reset_draft();
        self.address = Some(Ipv4Addr::LOCALHOST);
        self.save(hub);
    }

    pub fn benchmark_host(&mut self, port: u16, hub: &mut Option<Hub>) {
        self.address = Some(Ipv4Addr::LOCALHOST);
        self.port = port.to_string();
        self.save(hub);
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
            https,
        };
        next.choose(self.choices());
        // Only what devices are told changes, so the running Hub keeps its socket.
        if hub
            .as_ref()
            .is_some_and(|hub| hub.address == next.address.into())
        {
            next.save(&self.path)
                .map_err(|_| "Could not save the Hub settings. Try again.")?;
            self.saved = Some(next);
            self.message = None;
            self.reset_draft();
            return Ok(());
        }
        // The same port on another address is a separate socket, so both can be
        // open at once.
        let opened = next.listen(self.profile());
        if hub.is_some()
            && let Err(error) = &opened
        {
            return Err(start_error(error));
        }
        next.save(&self.path)
            .map_err(|_| "Could not save the Hub settings. Try again.")?;
        let previous = self.saved.replace(next).filter(|_| hub.is_some());
        // Both Hubs use the same title and settings files, so only one serves.
        *hub = None;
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
        if saved.save(&self.path).is_err() {
            saved.protected_secret = previous;
            return Err("Could not save the new secret. The existing pairing is still valid.");
        }
        if let Some(hub) = hub {
            hub.replace_secret(&secret);
        }
        self.conceal();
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
            "Send the time, models and cost of each session and which one started it.",
        );
        ui.add_enabled_ui(choices.sessions, |ui| {
            switch_row(ui, "Project names", &mut choices.projects);
        });
        note(
            ui,
            "Let other devices show the tokens, models and cost of each project. Folders are never sent.",
        );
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
            self.address != Some(*saved.address.ip())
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
        let listening = if self.shared_https().is_empty() {
            "Listening on port {port}"
        } else {
            "Hub listening locally on port {port}"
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
        if let Some(hub) = hub.as_ref() {
            let chosen = address_ui(ui, hub, self.shared_https());
            if let (Some(address), Some(saved)) = (chosen, &self.saved) {
                match saved.secret() {
                    Ok(secret) => self.pair.open(address, &secret),
                    Err(_) => self.message = Some((true, UNREADABLE_SECRET)),
                }
            }
        }
        let address = hub.as_ref();
        let address = address.and_then(|hub| phone_address(hub, self.shared_https()));
        self.pair.keep(address.as_deref());
        self.pair.ui(ui);
        self.secret_ui(ui, hub.as_ref());
        let language = desktop_locale::language(ui);
        let label = |address| address_label(address, language);
        // Behind a proxy the Hub only listens on this PC, so there is nothing to choose.
        let direct = self.https.trim().is_empty();
        if direct {
            let addresses = self.addresses.iter().copied().map(label);
            let selected = self.address.map(label).unwrap_or_default();
            if let Some(index) = menu(ui, "Address", &selected, addresses) {
                self.address = self.addresses.get(index).copied();
            }
        }
        if direct && self.addresses_unavailable {
            note(
                ui,
                "Windows could not list network addresses. Try refreshing.",
            );
        }
        rows::row(ui, "Port", None, 84.0, |ui, title| {
            let port = rows::text_edit(&mut self.port)
                .desired_width(68.0)
                .align(egui::Align2::RIGHT_CENTER)
                .char_limit(5);
            ui.add(port).labelled_by(title);
        });
        self.https_ui(ui);
        if direct {
            note(
                ui,
                "Other devices connect using the URL above with the shared secret. Windows may prompt to allow incoming connections the first time. For cross-network use, run Tailscale or ZeroTier on both sides - the virtual IP works the same.",
            );
        }
        ui.add_space(3.0);
        rows::actions(ui, |ui| {
            let ready = hub.is_none() || self.changed();
            if ui
                .add_enabled(ready, egui::Button::new(phrase(ui, "Save")))
                .clicked()
            {
                self.save(hub);
                started = hub.is_some();
            }
            if direct && ui.button(phrase(ui, "Refresh addresses")).clicked() {
                self.refresh_addresses();
            }
        });
        started
    }

    fn https_ui(&mut self, ui: &mut Ui) {
        let state = if self.shared_https().is_empty() {
            "Optional"
        } else {
            "Enabled"
        };
        let open = mem::take(&mut self.show_https).then_some(true);
        rows::fold_row(ui, "HTTPS reverse proxy", state, open, |ui| {
            let https = rows::text_edit(&mut self.https).char_limit(512);
            rows::hint_field(ui, "HTTPS address", "https://hub.example.com", https);
            note(
                ui,
                "Enter the HTTPS address of a reverse proxy on this computer. Forward it to the Hub’s local port. Leave this blank for direct LAN access.",
            );
        });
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
        note(ui, "Shared Secret");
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

/// The address that a phone can use, if there is one.
fn phone_address(hub: &Hub, https: &str) -> Option<String> {
    if !https.is_empty() {
        return pair_phone::is_public(https).then(|| https.to_owned());
    }
    (!hub.address.ip().is_loopback()).then(|| format!("http://{}", hub.address))
}

/// Shows the addresses. Returns the one that a phone should be paired with.
fn address_ui(ui: &mut Ui, hub: &Hub, https: &str) -> Option<String> {
    let port = hub.address.port();
    let loopback = hub.address.ip().is_loopback();
    if !https.is_empty() {
        note(ui, "Other devices connect with:");
    } else if loopback {
        note(
            ui,
            "Only apps on this PC can connect. Choose a LAN or Tailscale address below for other devices.",
        );
    } else {
        note(ui, "Other devices connect with:");
    }
    let look = Look::of(ui);
    let phone = phone_address(hub, https);
    let mut pair = None;
    let mut row = |url: String| {
        let frame = egui::Frame::new()
            .fill(look.overlay(0.05))
            .stroke(egui::Stroke::new(1.0, look.line(0.18)))
            .corner_radius(7)
            .inner_margin(egui::Margin::symmetric(7, 4));
        frame.show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 22.0;
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let copy = rows::named_icon_button(ui, icons::COPY, "Copy");
                    let copy = copy
                        .on_hover_text(fill(ui, "Copy {url}", &[("url", &url)]))
                        .clicked();
                    if phone.as_ref() == Some(&url) {
                        let label = fill(ui, "Pair phone at {url}", &[("url", &url)]);
                        let code = rows::named_icon_button(ui, icons::QR_CODE, "Pair phone");
                        if code.on_hover_text(label).clicked() {
                            pair = Some(url.clone());
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(&url).truncate());
                    });
                    if copy {
                        ui.ctx().copy_text(url);
                    }
                });
            });
        });
    };
    if !https.is_empty() {
        row(https.to_owned());
        return pair;
    }
    row(format!("http://{}", hub.address));
    if loopback {
        row(format!("http://10.0.2.2:{port}"));
        note(
            ui,
            "An Android emulator on this PC uses the second address.",
        );
    } else if matches!(hub.address.ip(), std::net::IpAddr::V4(ip) if !is_tailscale(ip)) {
        note(
            ui,
            "In Android, allow a private Wi-Fi address as the main Hub to use this address.",
        );
    }
    pair
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::SocketAddr;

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
        assert!(labels.contains_key(&format!("Listening on port {port}")));
        assert!(!labels["Save"]);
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
        };
        sync.choose(all);
        assert_eq!(AndroidSync::open(&profile.0).0.choices(), all);
        let labels = rows::drawn(|ui| sync.sessions_ui(ui));
        assert!(labels["Session details"] && labels["Project names"]);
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
        assert!(labels.contains_key(&lan) && labels.contains_key("Refresh addresses"));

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
        assert!(labels.contains_key("Other devices connect with:"));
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
        let taken = local_addresses().unwrap();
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

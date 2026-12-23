use crate::dpapi;
use crate::hub::{self, Hub, HubSettings};
use eframe::egui::{self, Color32, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{mem, ptr, slice};
use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetIpAddrTable, MIB_IPADDR_DELETED, MIB_IPADDR_DISCONNECTED, MIB_IPADDRROW_XP, MIB_IPADDRTABLE,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

const SETTINGS_VERSION: u8 = 1;
const DEFAULT_PORT: u16 = 17324;
const MAX_SETTINGS_BYTES: u64 = 16 * 1024;
const RETRY_START: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);
const SECRET_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

#[derive(Deserialize, Serialize)]
struct SavedPairing {
    version: u8,
    enabled: bool,
    address: SocketAddrV4,
    protected_secret: Vec<u8>,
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
        fs::rename(staging, path)
    }

    fn secret(&self) -> io::Result<String> {
        let bytes = dpapi::unprotect(&self.protected_secret, None)?;
        if bytes.len() != 26 || !bytes.iter().all(|byte| SECRET_ALPHABET.contains(byte)) {
            return Err(invalid_settings());
        }
        String::from_utf8(bytes).map_err(|_| invalid_settings())
    }

    fn start(&self, profile: &Path) -> io::Result<Hub> {
        Hub::start(HubSettings::new(&self.address.to_string(), self.secret()?)?.in_profile(profile))
    }
}

fn invalid_settings() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid Android Sync settings")
}

fn new_secret() -> io::Result<String> {
    let mut random = [0u8; 26];
    // The system RNG accepts a null algorithm handle in this mode.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            random.as_mut_ptr(),
            random.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(io::Error::other("Could not generate a pairing secret"));
    }
    Ok(random
        .map(|byte| char::from(SECRET_ALPHABET[usize::from(byte & 31)]))
        .into_iter()
        .collect())
}

fn is_tailscale(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    first == 100 && (64..128).contains(&second)
}

fn local_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut size = 0;
    let mut result = unsafe { GetIpAddrTable(ptr::null_mut(), &mut size, 0) };
    for _ in 0..3 {
        if result != ERROR_INSUFFICIENT_BUFFER {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let offset = mem::offset_of!(MIB_IPADDRTABLE, table);
        let mut bytes = vec![0u32; (size as usize).div_ceil(mem::size_of::<u32>())];
        let table = bytes.as_mut_ptr().cast::<MIB_IPADDRTABLE>();
        // The buffer is aligned for the table's u32 members. The API may ask
        // for a larger buffer if the adapters change between the two calls.
        result = unsafe { GetIpAddrTable(table, &mut size, 0) };
        if result != 0 {
            continue;
        }
        let count = bytes.first().copied().unwrap_or_default() as usize;
        let capacity = (size as usize).saturating_sub(offset) / mem::size_of::<MIB_IPADDRROW_XP>();
        if (size as usize) < offset
            || count > capacity
            || size as usize > mem::size_of_val(bytes.as_slice())
        {
            return Err(invalid_settings());
        }
        // The API returns count initialized rows after the count field.
        let rows = unsafe {
            slice::from_raw_parts(
                table.cast::<u8>().add(offset).cast::<MIB_IPADDRROW_XP>(),
                count,
            )
        };
        let mut addresses: Vec<_> = rows
            .iter()
            .filter(|row| {
                u32::from(row.wType) & (MIB_IPADDR_DELETED | MIB_IPADDR_DISCONNECTED) == 0
            })
            .map(|row| Ipv4Addr::from(row.dwAddr.to_ne_bytes()))
            .filter(|address| !address.is_loopback() && hub::allowed_bind(*address))
            .collect();
        addresses.sort_unstable_by_key(|address| (!is_tailscale(*address), *address));
        addresses.dedup();
        return Ok(addresses);
    }
    Err(io::Error::from_raw_os_error(result as i32))
}

fn address_label(address: Ipv4Addr) -> String {
    if address.is_loopback() {
        return format!("{address} (this PC only)");
    }
    if is_tailscale(address) {
        return format!("{address} (Tailscale range)");
    }
    address.to_string()
}

fn start_error(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::AddrInUse => "That port is in use. Choose another port.",
        io::ErrorKind::AddrNotAvailable => {
            "That address is unavailable. Refresh and choose a current address."
        }
        io::ErrorKind::PermissionDenied => {
            "Windows did not allow sharing on that address and port."
        }
        _ => "Could not start Android Sync. Check the address and saved pairing.",
    }
}

pub struct AndroidSync {
    path: PathBuf,
    saved: Option<SavedPairing>,
    address: Option<Ipv4Addr>,
    port: String,
    addresses: Vec<Ipv4Addr>,
    addresses_unavailable: bool,
    message: Option<(bool, &'static str)>,
    retry: Option<(Instant, Duration)>,
    revealed_secret: Option<String>,
    confirm_reset: bool,
}

impl AndroidSync {
    pub fn open(profile: &Path) -> (Self, Option<Hub>) {
        let path = profile.join("android-sync.json");
        let (saved, message) = match SavedPairing::load(&path) {
            Ok(saved) => (Some(saved), None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, None),
            Err(_) => (
                None,
                Some((
                    true,
                    "Could not read the saved Android Sync settings. Set up a new pairing to share again.",
                )),
            ),
        };
        let mut sync = Self {
            path,
            address: saved.as_ref().map(|saved| *saved.address.ip()),
            port: saved
                .as_ref()
                .map_or(DEFAULT_PORT, |saved| saved.address.port())
                .to_string(),
            saved,
            addresses: Vec::new(),
            addresses_unavailable: false,
            message,
            retry: None,
            revealed_secret: None,
            confirm_reset: false,
        };
        let hub = sync.resume(RETRY_START);
        (sync, hub)
    }

    /// Starts the saved pairing. The network or Tailscale can come up after
    /// Windows signs in, so a missing address is tried again after `wait`.
    fn resume(&mut self, wait: Duration) -> Option<Hub> {
        self.retry = None;
        let saved = self.saved.as_ref().filter(|saved| saved.enabled)?;
        match saved.start(self.profile()) {
            Ok(hub) => {
                self.message = None;
                Some(hub)
            }
            Err(error) => {
                let message = if error.kind() == io::ErrorKind::AddrNotAvailable {
                    self.retry = Some((Instant::now() + wait, wait));
                    "The saved address is not available yet. Sharing starts when it is."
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
        let Some((due, wait)) = self.retry else {
            return false;
        };
        // Choosing another address or port replaces the saved pairing.
        let unchanged = self.saved.as_ref().is_some_and(|saved| {
            self.address == Some(*saved.address.ip())
                && self.port.trim() == saved.address.port().to_string()
        });
        if hub.is_some() || !unchanged {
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
    }

    fn start(&mut self, hub: &mut Option<Hub>) -> Result<(), &'static str> {
        let address = self.address.ok_or("Choose a local address first.")?;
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
            dpapi::protect(secret.as_bytes(), None)
                .map_err(|_| "Windows could not protect the pairing secret.")?
        };
        let saved = SavedPairing {
            version: SETTINGS_VERSION,
            enabled: true,
            address: SocketAddrV4::new(address, port),
            protected_secret,
        };
        let started = saved
            .start(self.profile())
            .map_err(|error| start_error(&error))?;
        saved
            .save(&self.path)
            .map_err(|_| "Could not save Android Sync settings. Sharing is off.")?;
        self.saved = Some(saved);
        *hub = Some(started);
        Ok(())
    }

    fn stop(&mut self, hub: &mut Option<Hub>) -> Result<(), &'static str> {
        self.conceal();
        self.retry = None;
        // Turn off network access even when the profile cannot be written.
        *hub = None;
        if let Some(saved) = &mut self.saved {
            saved.enabled = false;
            if saved.save(&self.path).is_err() {
                saved.enabled = true;
                return Err(
                    "Sharing stopped for this run. Could not save that change. Try turning it off again.",
                );
            }
        }
        Ok(())
    }

    fn rotate(&mut self, hub: Option<&Hub>) -> Result<(), &'static str> {
        let saved = self
            .saved
            .as_mut()
            .ok_or("Start sharing to set up a pairing first.")?;
        let secret = new_secret().map_err(|_| "Could not generate a pairing secret.")?;
        let protected = dpapi::protect(secret.as_bytes(), None)
            .map_err(|_| "Windows could not protect the pairing secret.")?;
        let previous = mem::replace(&mut saved.protected_secret, protected);
        if saved.save(&self.path).is_err() {
            saved.protected_secret = previous;
            return Err("Could not save the new secret. The existing pairing is still valid.");
        }
        if let Some(hub) = hub {
            hub.replace_secret(secret);
        }
        self.conceal();
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut Ui, hub: &mut Option<Hub>) -> bool {
        let mut started = false;
        let running = hub.is_some();
        ui.heading("Android Sync");
        ui.horizontal(|ui| {
            ui.label("Sharing");
            ui.strong(if running { "On" } else { "Off" });
        });

        if !running {
            ui.label("Choose a local address your phone can reach.");
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("android-sync-address")
                    .selected_text(
                        self.address
                            .map_or_else(|| "Choose an address".to_owned(), address_label),
                    )
                    .show_ui(ui, |ui| {
                        for &address in &self.addresses {
                            ui.selectable_value(
                                &mut self.address,
                                Some(address),
                                address_label(address),
                            );
                        }
                    });
                if ui.button("Refresh addresses").clicked() {
                    self.refresh_addresses();
                }
            });
            if self.addresses_unavailable {
                ui.label("Windows could not list network addresses. Try refreshing.");
            }
            ui.horizontal(|ui| {
                let label = ui.label("Port");
                ui.add(
                    egui::TextEdit::singleline(&mut self.port)
                        .desired_width(80.0)
                        .char_limit(5),
                )
                .labelled_by(label.id);
            });
            if ui
                .add_enabled(self.address.is_some(), egui::Button::new("Start sharing"))
                .clicked()
            {
                self.message = match self.start(hub) {
                    Ok(()) => {
                        started = true;
                        None
                    }
                    Err(message) => Some((true, message)),
                };
            }
        }

        if let Some(host) = hub.as_ref() {
            let loopback = host.address.ip().is_loopback();
            let url = if loopback {
                format!("http://10.0.2.2:{}", host.address.port())
            } else {
                format!("http://{}", host.address)
            };
            ui.label(if loopback {
                "Android emulator address"
            } else {
                "Hub address"
            });
            ui.horizontal_wrapped(|ui| {
                ui.monospace(&url);
                if ui.button("Copy address").clicked() {
                    ui.ctx().copy_text(url);
                }
            });
            if loopback {
                ui.label(
                    "For a physical phone, stop sharing and choose your LAN or Tailscale address.",
                );
            }
            ui.label("In Android Connection settings, enter this address and the pairing secret.");
            if loopback || self.address.is_some_and(|address| !is_tailscale(address)) {
                ui.label(
                    "For this address, allow a private Wi-Fi address as the main Hub in Android.",
                );
            }
        }
        if hub.is_some() || self.saved.as_ref().is_some_and(|saved| saved.enabled) {
            let label = if hub.is_some() {
                "Stop sharing"
            } else {
                "Keep sharing off"
            };
            if ui.button(label).clicked() {
                self.message = self.stop(hub).err().map(|message| (true, message));
            }
        }
        if let Some(saved) = &self.saved {
            ui.separator();
            ui.label("Pairing secret");
            ui.horizontal_wrapped(|ui| {
                if self.revealed_secret.is_some() {
                    if ui.button("Hide secret").clicked() {
                        self.revealed_secret = None;
                    }
                } else if ui.button("Show secret").clicked() {
                    match saved.secret() {
                        Ok(secret) => self.revealed_secret = Some(secret),
                        Err(_) => {
                            self.message = Some((
                                true,
                                "Windows could not read this secret. Reset it to pair again.",
                            ))
                        }
                    }
                }
                if ui.button("Reset secret…").clicked() {
                    self.revealed_secret = None;
                    self.confirm_reset = true;
                }
            });
            if let Some(secret) = &self.revealed_secret {
                ui.monospace(secret);
            }
            if self.confirm_reset {
                ui.label("Resetting the secret disconnects paired devices. Pair them again with the new secret.");
                ui.horizontal(|ui| {
                    if ui.button("Reset secret").clicked() {
                        self.message = match self.rotate(hub.as_ref()) {
                            Ok(()) => Some((false, "Pairing secret reset.")),
                            Err(message) => Some((true, message)),
                        };
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_reset = false;
                    }
                });
            }
        }
        if let Some((error, message)) = self.message {
            let text = RichText::new(message);
            ui.label(if error {
                text.color(if ui.visuals().dark_mode {
                    Color32::LIGHT_RED
                } else {
                    ui.visuals().error_fg_color
                })
            } else {
                text
            });
        }
        started
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    struct Profile(PathBuf);

    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("android-sync.json"));
            let _ = fs::remove_file(self.0.join("android-sync.tmp"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn pairing_survives_restart_and_persists_only_a_protected_secret() {
        let profile =
            Profile(std::env::temp_dir().join(format!("token-monitor-{}", new_secret().unwrap())));
        fs::create_dir(&profile.0).unwrap();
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
        assert!(!fs::read_to_string(&sync.path).unwrap().contains(&secret));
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

    #[test]
    fn saved_pairing_waits_for_its_address_until_it_changes_or_is_turned_off() {
        let profile =
            Profile(std::env::temp_dir().join(format!("token-monitor-{}", new_secret().unwrap())));
        fs::create_dir(&profile.0).unwrap();
        let taken = local_addresses().unwrap();
        let missing = (1..255)
            .map(|last| Ipv4Addr::new(100, 127, 254, last))
            .find(|address| !taken.contains(address))
            .unwrap();
        SavedPairing {
            version: SETTINGS_VERSION,
            enabled: true,
            address: SocketAddrV4::new(missing, DEFAULT_PORT),
            protected_secret: dpapi::protect(new_secret().unwrap().as_bytes(), None).unwrap(),
        }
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

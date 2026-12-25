use super::profile_json;
use crate::desktop_locale::phrase;
use crate::desktop_look::rows::{hint_field, note, text_edit};
use crate::outbound::{Policy, unquote};
use axum::http::{Uri, uri::Authority};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv6Addr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{PoisonError, RwLock};

const LIMIT: usize = 2000;
pub(super) const VARIABLES: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];

type SavedRoute = Result<Option<Route>, &'static str>;

// Requests and provider CLIs read this each time, so a save applies to the next one.
static ACTIVE: RwLock<SavedRoute> = RwLock::new(Ok(None));

const LOCAL_BYPASS: [&str; 8] = [
    "localhost",
    ".localhost",
    "127.0.0.1",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "::1",
    "fe80::/10",
    "loopback",
];

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Saved {
    address: String,
    bypass: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Route {
    address: String,
    bypass: Vec<String>,
    no_proxy: String,
}

impl Route {
    pub fn apply(&self, command: &mut Command) {
        for key in VARIABLES {
            command.env_remove(key);
        }
        command
            .env("HTTP_PROXY", &self.address)
            .env("HTTPS_PROXY", &self.address)
            .env("NO_PROXY", &self.no_proxy);
    }
}

pub(super) fn active() -> SavedRoute {
    ACTIVE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn policy_for(saved: SavedRoute, env: impl Fn(&str) -> Option<String>) -> Policy {
    match saved {
        Ok(Some(route)) => Policy::fixed(&route.address, &route.bypass),
        Ok(None) => Policy::from_env(env),
        Err(_) => Policy::blocked(),
    }
}

/// The saved proxy, then the environment, then the system proxy.
pub(crate) fn policy() -> Policy {
    policy_for(active(), |name| std::env::var(name).ok())
}

/// Gives a provider CLI the saved proxy. Without one it keeps its environment.
pub(super) fn apply(command: &mut Command) -> Result<(), &'static str> {
    apply_saved(active(), command)
}

fn apply_saved(saved: SavedRoute, command: &mut Command) -> Result<(), &'static str> {
    if let Some(route) = saved? {
        route.apply(command);
    }
    Ok(())
}

impl Saved {
    fn parse(&self) -> Result<Option<(String, Vec<String>)>, &'static str> {
        if self.address.len() > LIMIT || self.bypass.len() > LIMIT {
            return Err("The proxy address or bypass list is too long.");
        }
        let address = unquote(&self.address);
        if address.is_empty() {
            if self.bypass.trim().is_empty() {
                return Ok(None);
            }
            return Err("Enter a proxy address before setting bypass hosts.");
        }
        let address = proxy_address(&self.address)?;
        let bypass = bypass_entries(&self.bypass)?;
        Ok(Some((address, bypass)))
    }

    fn normalized(&self) -> Result<Self, &'static str> {
        let Some((address, bypass)) = self.parse()? else {
            return Ok(Self::default());
        };
        Ok(Self {
            address,
            bypass: bypass.join(","),
        })
    }

    fn route(&self) -> Result<Option<Route>, &'static str> {
        let Some((address, bypass)) = self.parse()? else {
            return Ok(None);
        };
        let no_proxy = if bypass.iter().any(|host| host == "*") {
            "*".to_owned()
        } else {
            let mut entries = Vec::new();
            for entry in &bypass {
                let (host, port, ip) = authority(entry).ok_or("Invalid proxy bypass host.")?;
                push_unique(&mut entries, entry.clone());
                if !ip {
                    push_unique(&mut entries, format!(".{host}{port}"));
                }
            }
            for host in LOCAL_BYPASS {
                push_unique(&mut entries, host.to_owned());
            }
            entries.join(",")
        };
        Ok(Some(Route {
            address,
            bypass,
            no_proxy,
        }))
    }
}

pub(super) struct Settings {
    path: PathBuf,
    route: Result<Option<Route>, &'static str>,
    draft: Saved,
    message: Option<&'static str>,
}

impl Settings {
    pub fn open(path: PathBuf) -> Self {
        let saved = match profile_json::read_limited::<serde_json::Value>(&path, 32 * 1024) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
            Ok(value) if value.is_object() => {
                serde_json::from_value::<Saved>(value).map_err(std::io::Error::other)
            }
            Ok(_) => Err(std::io::ErrorKind::InvalidData.into()),
            Err(error) => Err(error),
        }
        .map_err(|_| "Could not read the saved proxy.")
        .and_then(|saved| saved.normalized());
        let route = saved
            .as_ref()
            .map_err(|&error| error)
            .and_then(Saved::route);
        Self {
            path,
            message: route.as_ref().err().copied(),
            route,
            draft: saved.unwrap_or_default(),
        }
    }

    pub fn route(&self) -> SavedRoute {
        self.route.clone()
    }

    pub fn activate(&self) {
        *ACTIVE.write().unwrap_or_else(PoisonError::into_inner) = self.route();
    }

    pub fn source(&self) -> &'static str {
        match self.route {
            Ok(Some(_)) => "setting",
            Ok(None) => "inherited",
            Err(_) => "invalid",
        }
    }

    pub fn save(&mut self, candidate: Saved) -> Result<(), &'static str> {
        let entry = candidate.normalized()?;
        let route = entry.route()?;
        profile_json::write(&self.path, &entry)
            .map_err(|_| "Could not save the proxy setting. Try again.")?;
        self.route = Ok(route);
        self.draft = entry;
        self.activate();
        Ok(())
    }

    /// Returns true after a save, when open connections need the new route.
    pub fn ui(&mut self, ui: &mut Ui) -> bool {
        let mut saved = false;
        ui.label(phrase(ui, "Network proxy"));
        let status = match &self.route {
            Ok(Some(_)) => "Using this proxy",
            Ok(None) if policy().follows_system() => "Using system proxy",
            Ok(None) => "Using HTTP(S)_PROXY",
            Err(_) => "Invalid — requests blocked",
        };
        note(ui, status);
        let address = text_edit(&mut self.draft.address).char_limit(LIMIT + 1);
        hint_field(ui, "Proxy URL", "http://127.0.0.1:7890", address);
        let bypass = text_edit(&mut self.draft.bypass).char_limit(LIMIT + 1);
        let example = "example.com, .internal.net, 10.0.0.1:8080";
        hint_field(ui, "Bypass proxy for", example, bypass);
        ui.horizontal_wrapped(|ui| {
            let candidate = if ui.button(phrase(ui, "Save proxy")).clicked() {
                Some(self.draft.clone())
            } else if ui.button(phrase(ui, "Clear proxy")).clicked() {
                Some(Saved::default())
            } else {
                None
            };
            if let Some(candidate) = candidate {
                self.message = Some(match self.save(candidate) {
                    Ok(()) => {
                        saved = true;
                        "Saved the proxy setting."
                    }
                    Err(error) => error,
                });
            }
        });
        if let Some(message) = self.message {
            note(ui, message);
        }
        note(
            ui,
            "Used for AI tool limits, Provider status and Hub sync. While set, it replaces \
             HTTP(S)_PROXY and NO_PROXY for these requests, so list any hosts to bypass here. \
             Local addresses and a Hub on your own network stay direct. Leave empty to use the \
             environment or system proxy.",
        );
        saved
    }
}

fn proxy_address(address: &str) -> Result<String, &'static str> {
    if address.len() > LIMIT {
        return Err("The proxy address is too long.");
    }
    let address = unquote(address);
    if !address.is_ascii() || address.contains(['@', '%', '#', '?', '\\']) {
        return Err("Enter an HTTP or HTTPS proxy origin without credentials.");
    }
    let with_scheme = if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    let uri: Uri = with_scheme
        .parse()
        .map_err(|_| "Enter a valid proxy address.")?;
    let scheme = uri
        .scheme_str()
        .ok_or("Enter an HTTP or HTTPS proxy address.")?;
    if !matches!(scheme, "http" | "https") || uri.path() != "/" || uri.query().is_some() {
        return Err("Use an HTTP or HTTPS proxy origin without a path or query.");
    }
    let authority = uri.authority().ok_or("Enter a proxy host.")?;
    let (host, port, _) = parse_authority(authority).ok_or("Use a valid proxy host and port.")?;
    let port = match (scheme, port.as_str()) {
        ("http", ":80") | ("https", ":443") => "",
        _ => &port,
    };
    Ok(format!("{scheme}://{host}{port}"))
}

fn authority(input: &str) -> Option<(String, String, bool)> {
    let parsed: Authority = input.parse().ok()?;
    parse_authority(&parsed)
}

fn parse_authority(parsed: &Authority) -> Option<(String, String, bool)> {
    let raw = parsed.as_str();
    if raw.contains(['@', '%']) {
        return None;
    }
    let input = parsed.host();
    let (host, ip) = host_name(input)?;
    let rest = raw.strip_prefix(input)?;
    let port = if rest.is_empty() {
        String::new()
    } else {
        let digits = rest.strip_prefix(':')?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number: u16 = digits.parse().ok()?;
        if number == 0 {
            return None;
        }
        format!(":{number}")
    };
    Some((host, port, ip))
}

fn host_name(input: &str) -> Option<(String, bool)> {
    if let Some(literal) = input
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        return literal
            .parse::<Ipv6Addr>()
            .ok()
            .map(|ip| (format!("[{ip}]"), true));
    }
    if let Ok(ip @ IpAddr::V4(_)) = input.parse::<IpAddr>() {
        return Some((ip.to_string(), true));
    }
    let name = input
        .strip_suffix('.')
        .unwrap_or(input)
        .to_ascii_lowercase();
    let last = name.rsplit('.').next()?;
    if last.bytes().all(|byte| byte.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|part| part.bytes().all(|byte| byte.is_ascii_hexdigit()))
        || name.len() > 253
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        })
    {
        return None;
    }
    Some((
        if input.ends_with('.') {
            format!("{name}.")
        } else {
            name
        },
        false,
    ))
}

fn bypass_entries(input: &str) -> Result<Vec<String>, &'static str> {
    if input.len() > LIMIT {
        return Err("The proxy bypass list is too long.");
    }
    let mut output = Vec::new();
    for entry in input
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',' || ch == ';')
        .filter(|entry| !entry.is_empty())
    {
        if entry == "*" {
            push_unique(&mut output, entry.to_owned());
            continue;
        }
        if let Ok(ip) = entry.parse::<Ipv6Addr>() {
            push_unique(&mut output, format!("[{ip}]"));
            continue;
        }
        let entry = entry
            .strip_prefix("*.")
            .or_else(|| entry.strip_prefix('.'))
            .unwrap_or(entry);
        let (host, port, _) = authority(entry)
            .filter(|(host, _, _)| !host.ends_with('.'))
            .ok_or("Use hostnames or IP addresses in the bypass list.")?;
        push_unique(&mut output, format!("{host}{port}"));
    }
    Ok(output)
}

fn push_unique(entries: &mut Vec<String>, value: String) {
    if !entries.contains(&value) {
        entries.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_proxy_origins_without_persisting_credentials() {
        assert_eq!(
            proxy_address("localhost:7890").unwrap(),
            "http://localhost:7890"
        );
        assert_eq!(
            proxy_address("\"https://EXAMPLE.com:443/\"").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            proxy_address("https://proxy.example.:443").unwrap(),
            "https://proxy.example."
        );
        for invalid in [
            "socks5://example.com:7890",
            "http://a:b@example.com",
            "http://host/path",
            "http://host:0",
            "http://host:65536",
            "http://host#fragment",
            "http://host?query",
            "http://0177.0.0.1",
            "http://127.1",
            "http://[fe80::1%25zone]",
        ] {
            assert!(proxy_address(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_provider_cli_gets_the_saved_proxy_and_an_invalid_one_stops_it() {
        let saved = Saved {
            address: "127.0.0.1:7890".into(),
            bypass: "example.test".into(),
        };
        let mut command = Command::new("muse");
        apply_saved(Ok(None), &mut command).unwrap();
        assert_eq!(command.get_envs().count(), 0);
        apply_saved(saved.route(), &mut command).unwrap();
        let set = |name: &str| {
            let mut envs = command.get_envs();
            let (_, value) = envs.find(|(key, _)| *key == name).unwrap();
            value.map(|value| value.to_str().unwrap().to_owned())
        };
        for name in ["HTTP_PROXY", "HTTPS_PROXY"] {
            assert_eq!(set(name).as_deref(), Some("http://127.0.0.1:7890"));
        }
        assert_eq!(set("ALL_PROXY"), None);
        assert!(set("NO_PROXY").unwrap().contains("example.test"));
        assert!(apply_saved(Err("invalid"), &mut Command::new("muse")).is_err());
    }

    #[test]
    fn a_saved_proxy_replaces_the_environment_and_an_invalid_one_blocks() {
        use crate::outbound::Route as Outbound;
        let env = |name: &str| {
            (name == "HTTPS_PROXY").then(|| "http://environment.invalid:8080".to_owned())
        };
        let host = |saved, url: &str| match policy_for(saved, env).route(&url.parse().unwrap()) {
            Outbound::Direct => "direct".to_owned(),
            Outbound::System => "system".to_owned(),
            Outbound::Proxy(address) => address.host_str().unwrap().to_owned(),
            Outbound::Blocked => "blocked".to_owned(),
        };
        let saved = Saved {
            address: "saved.invalid:7890".into(),
            bypass: ".example.test, provider.test:8443".into(),
        };
        let route = saved.route();
        for (url, expected) in [
            ("https://provider.test/usage", "saved.invalid"),
            ("https://provider.test:8443/usage", "direct"),
            ("https://api.example.test/usage", "direct"),
            ("https://127.0.0.1/usage", "direct"),
        ] {
            assert_eq!(host(route.clone(), url), expected, "{url}");
        }
        assert_eq!(
            host(Ok(None), "https://provider.test"),
            "environment.invalid"
        );
        assert_eq!(host(Err("unreadable"), "https://provider.test"), "blocked");
        assert_eq!(host(Err("unreadable"), "https://localhost"), "direct");
    }

    #[test]
    fn normalizes_and_expands_bypass_names_without_inheriting_another_list() {
        let saved = Saved {
            address: "proxy.test:8080".into(),
            bypass: "*.example.test ; Example.test; ::1, [2001:0db8::1]:443, 127.0.0.1".into(),
        };
        let route = saved.route().unwrap().unwrap();
        assert_eq!(
            route.no_proxy,
            "example.test,.example.test,[::1],[2001:db8::1]:443,127.0.0.1,localhost,.localhost,127.0.0.0/8,169.254.0.0/16,::1,fe80::/10,loopback"
        );
        for invalid in [
            "10.0.0.0/8",
            "https://host",
            "*.foo.*",
            "foo.example.",
            "[::1]:0",
            "foo:99999",
        ] {
            assert!(bypass_entries(invalid).is_err(), "{invalid}");
        }
        let overlong = Saved {
            address: "proxy.test:8080".into(),
            bypass: format!("{}*.example.test", " ".repeat(LIMIT - 1)),
        };
        assert!(overlong.normalized().is_err());
    }
}

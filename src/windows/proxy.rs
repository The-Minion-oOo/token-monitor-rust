use super::appearance::muted;
use super::profile_json;
use axum::http::{Uri, uri::Authority};
use eframe::egui::{self, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv6Addr};
use std::path::PathBuf;
use std::process::Command;

const LIMIT: usize = 2000;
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
    no_proxy: String,
}

impl Route {
    pub fn apply(&self, command: &mut Command) {
        for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"] {
            command.env_remove(key);
        }
        command
            .env("HTTP_PROXY", &self.address)
            .env("HTTPS_PROXY", &self.address)
            .env("NO_PROXY", &self.no_proxy);
    }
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
            for entry in bypass {
                let (host, port, ip) = authority(&entry).ok_or("Invalid proxy bypass host.")?;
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
        Ok(Some(Route { address, no_proxy }))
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
        .map_err(|_| "Could not read the saved Codex proxy route.")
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

    pub fn route(&self) -> Result<Option<Route>, &'static str> {
        self.route.clone()
    }

    pub fn save(&mut self, candidate: Saved) -> Result<(), &'static str> {
        let entry = candidate.normalized()?;
        let route = entry.route()?;
        profile_json::write(&self.path, &entry)
            .map_err(|_| "Could not save the Codex proxy route.")?;
        self.route = Ok(route);
        self.draft = entry;
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        ui.separator();
        ui.label(RichText::new("Proxy for Codex checks").strong());
        let status = match &self.route {
            Ok(Some(_)) => "Saved proxy",
            Ok(None) => "Inherited Codex routing",
            Err(_) => "Checks paused until a valid route is saved",
        };
        ui.small(RichText::new(status).color(muted(ui)));
        let label = ui.label("HTTP or HTTPS proxy address");
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.address)
                .hint_text("http://127.0.0.1:7890")
                .char_limit(LIMIT + 1),
        )
        .labelled_by(label.id);
        let label = ui.label("Bypass hosts (optional)");
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.bypass)
                .hint_text("example.com, internal.example")
                .char_limit(LIMIT + 1),
        )
        .labelled_by(label.id);
        ui.horizontal_wrapped(|ui| {
            let candidate = if ui.button("Save proxy").clicked() {
                Some(self.draft.clone())
            } else if ui.button("Use inherited routing").clicked() {
                Some(Saved::default())
            } else {
                None
            };
            if let Some(candidate) = candidate {
                self.message = Some(match self.save(candidate) {
                    Ok(()) => "Saved the Codex route.",
                    Err(error) => error,
                });
            }
        });
        if let Some(message) = self.message {
            ui.small(message);
        }
    }
}

fn unquote(value: &str) -> &str {
    let address = value.trim();
    address
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .or_else(|| {
            address
                .strip_prefix('\'')
                .and_then(|text| text.strip_suffix('\''))
        })
        .unwrap_or(address)
        .trim()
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

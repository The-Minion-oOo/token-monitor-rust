//! Chooses the proxy or direct route for desktop requests.
//! A saved proxy comes first, then the proxy environment variables, then the
//! system proxy. Local addresses are always direct.

use reqwest::{Client, ClientBuilder, Proxy, Url, redirect};
use std::net::IpAddr;

#[cfg(windows)]
mod system;

// Holds credentials when they come from the environment, so it has no Debug.
#[derive(Clone)]
pub(crate) enum Route {
    Direct,
    System,
    Proxy(Url),
    /// A proxy is configured but unusable. Sending directly would ignore it.
    Blocked,
}

#[derive(Clone, Default)]
pub(crate) struct Policy(Option<Fixed>);

#[derive(Clone)]
struct Fixed {
    http: Route,
    https: Route,
    bypass: Vec<Bypass>,
}

#[derive(Clone)]
struct Bypass {
    host: String,
    port: Option<u16>,
}

/// The route in effect now. Windows can also have a saved proxy.
pub(crate) fn current() -> Policy {
    #[cfg(windows)]
    return crate::windows::proxy::policy();
    #[cfg(not(windows))]
    Policy::from_env(|name| std::env::var(name).ok())
}

impl Policy {
    pub fn from_env(read: impl Fn(&str) -> Option<String>) -> Self {
        let value = |name: &str| {
            [name.to_owned(), name.to_ascii_uppercase()]
                .iter()
                .filter_map(|name| read(name))
                .map(|value| unquote(&value).to_owned())
                .find(|value| !value.is_empty())
        };
        let http = value("http_proxy").or_else(|| value("all_proxy"));
        let Some(https) = value("https_proxy").or_else(|| http.clone()) else {
            return Self::default();
        };
        Self(Some(Fixed {
            http: http.map_or(Route::Direct, |address| proxy(&address)),
            https: proxy(&https),
            bypass: value("no_proxy")
                .unwrap_or_default()
                .split(|ch: char| ch.is_whitespace() || ch == ',')
                .filter(|entry| !entry.is_empty())
                .map(Bypass::parse)
                .collect(),
        }))
    }

    #[cfg(windows)]
    pub fn fixed(address: &str, bypass: &[String]) -> Self {
        let route = proxy(address);
        Self(Some(Fixed {
            http: route.clone(),
            https: route,
            bypass: bypass.iter().map(|entry| Bypass::parse(entry)).collect(),
        }))
    }

    #[cfg(windows)]
    pub fn blocked() -> Self {
        Self(Some(Fixed {
            http: Route::Blocked,
            https: Route::Blocked,
            bypass: Vec::new(),
        }))
    }

    #[cfg(windows)]
    pub fn follows_system(&self) -> bool {
        self.0.is_none()
    }

    pub fn route(&self, url: &Url) -> Route {
        let host = url.host_str().unwrap_or_default();
        if is_local(host) {
            return Route::Direct;
        }
        let Some(fixed) = &self.0 else {
            return Route::System;
        };
        let port = url.port_or_known_default();
        if fixed.bypass.iter().any(|entry| entry.matches(host, port)) {
            Route::Direct
        } else if url.scheme() == "http" {
            fixed.http.clone()
        } else {
            fixed.https.clone()
        }
    }

    /// A client that picks the route for each new connection and refuses redirects.
    pub fn client(&self) -> ClientBuilder {
        let builder = Client::builder().redirect(redirect::Policy::none());
        #[cfg(not(windows))]
        if self.0.is_none() {
            // reqwest reads the macOS system proxy. Linux has no other source.
            return builder;
        }
        let policy = self.clone();
        builder.proxy(Proxy::custom(move |url| {
            let route = policy.route(url);
            #[cfg(windows)]
            let route = match route {
                Route::System => system::route(url),
                route => route,
            };
            match route {
                Route::Direct | Route::System => None,
                Route::Proxy(address) => Some(address),
                // The .invalid domain never resolves, so the request fails here.
                Route::Blocked => {
                    Some(Url::parse("http://proxy.invalid:1").expect("a valid address"))
                }
            }
        }))
    }

    /// A client for one Hub. A Hub on this computer, the local network or
    /// Tailscale is direct. Plain HTTP is limited to those addresses, so its
    /// secret is never sent through a proxy.
    #[cfg(not(target_os = "macos"))]
    pub fn hub_client(&self, hub: &Url) -> ClientBuilder {
        if hub.scheme() == "http" || is_private_hub(hub) {
            Client::builder()
                .redirect(redirect::Policy::none())
                .no_proxy()
        } else {
            self.client()
        }
    }
}

impl Bypass {
    fn parse(entry: &str) -> Self {
        if let Ok(IpAddr::V6(ip)) = entry.parse() {
            return Self {
                host: format!("[{ip}]"),
                port: None,
            };
        }
        let (host, port) = entry
            .rsplit_once(':')
            .and_then(|(host, port)| Some((host, Some(port.parse().ok()?))))
            .unwrap_or((entry, None));
        let host = host.strip_prefix('*').unwrap_or(host);
        Self {
            host: if host.is_empty() {
                "*".to_owned()
            } else {
                host.strip_prefix('.').unwrap_or(host).to_ascii_lowercase()
            },
            port,
        }
    }

    fn matches(&self, host: &str, port: Option<u16>) -> bool {
        (self.port.is_none() || self.port == port)
            && (self.host == "*"
                || host
                    .strip_suffix(self.host.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
    }
}

pub(crate) fn unquote(value: &str) -> &str {
    let value = value.trim();
    ['"', '\'']
        .iter()
        .find_map(|&quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value)
        .trim()
}

fn proxy(address: &str) -> Route {
    let parsed = if address.contains("://") {
        Url::parse(address)
    } else {
        Url::parse(&format!("http://{address}"))
    };
    let Ok(mut url) = parsed else {
        return Route::Blocked;
    };
    let supported = match url.scheme() {
        "http" | "https" | "socks5h" => true,
        // Let the proxy look up the host, as the desktop reference does.
        "socks" | "socks5" => url.set_scheme("socks5h").is_ok(),
        _ => false,
    };
    // reqwest goes direct when it cannot read a proxy address, so check it here.
    let readable = url
        .as_str()
        .parse::<http::Uri>()
        .is_ok_and(|uri| uri.host().is_some_and(|host| !host.is_empty()));
    if supported && readable {
        Route::Proxy(url)
    } else {
        Route::Blocked
    }
}

fn ip(host: &str) -> Option<IpAddr> {
    host.trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .ok()
        .map(|ip| ip.to_canonical())
}

fn is_local(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    match ip(&host) {
        Some(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_link_local(),
        Some(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unicast_link_local(),
        None => {
            host == "localhost"
                || host.ends_with(".localhost")
                || cfg!(windows) && host == "loopback"
        }
    }
}

/// Judged from the address as written, without a DNS lookup.
#[cfg(not(target_os = "macos"))]
pub(crate) fn is_private_hub(hub: &Url) -> bool {
    let host = hub.host_str().unwrap_or_default();
    let host = host.strip_suffix('.').unwrap_or(host);
    is_local(host)
        || match ip(host) {
            Some(IpAddr::V4(ip)) => crate::hub::allowed_bind(ip),
            Some(IpAddr::V6(ip)) => ip.is_unique_local(),
            None => {
                !host.is_empty()
                    && (!host.contains('.')
                        || host.ends_with(".local")
                        || host.ends_with(".ts.net"))
            }
        }
}

#[cfg(all(test, windows))]
mod tests;

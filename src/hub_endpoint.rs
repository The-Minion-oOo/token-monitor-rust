use crate::hub_wire::UploadLimit;
use reqwest::{Url, header::HeaderValue};
use serde::de::DeserializeOwned;
#[cfg(desktop)]
use std::net::{IpAddr, SocketAddr};
use std::net::{Ipv4Addr, Ipv6Addr};

#[cfg_attr(windows, derive(Clone))]
pub(crate) struct Endpoint {
    pub(crate) stream: Url,
    pub(crate) authorization: HeaderValue,
    pub(crate) upload_limit: UploadLimit,
}

impl Endpoint {
    pub(crate) fn resource(&self, parts: &[&str]) -> Url {
        let mut url = self.stream.clone();
        url.path_segments_mut()
            .expect("a validated HTTP endpoint has a path")
            .pop()
            .pop()
            .extend(parts.iter().copied());
        url
    }

    /// What the programs on this computer call this Hub, whatever they connect to it for.
    pub(crate) fn hub_name(&self) -> String {
        crate::this_computer::hub_name(&self.resource(&[]))
    }

    #[cfg(desktop)]
    pub(crate) fn socket(&self) -> Option<SocketAddr> {
        let host = self
            .stream
            .host_str()?
            .trim_matches(['[', ']'])
            .parse()
            .ok()?;
        Some(SocketAddr::new(host, self.stream.port_or_known_default()?))
    }

    /// The kind of network and transport, for support reports.
    #[cfg(desktop)]
    pub(crate) fn route(&self) -> [&'static str; 2] {
        let host = self.stream.host_str().unwrap_or_default();
        let target = match self.socket() {
            Some(address) => network(address.ip()),
            None if host == "localhost" => "loopback",
            None if host.ends_with(".local") => "lan",
            None => "remote",
        };
        let transport = if self.stream.scheme() == "https" {
            "https"
        } else {
            "http"
        };
        [target, transport]
    }

    pub fn address(address: &str) -> Result<Url, &'static str> {
        let address = address.trim();
        if address.len() > 2048 {
            return Err("The Hub address is too long.");
        }
        let mut stream = Url::parse(address).map_err(|_| "Enter the Hub HTTP or HTTPS address.")?;
        if stream.host().is_none()
            || !stream.username().is_empty()
            || stream.password().is_some()
            || stream.query().is_some()
            || stream.fragment().is_some()
            || stream.port() == Some(0)
        {
            return Err("Enter a Hub address without credentials, a query, or a fragment.");
        }
        match stream.scheme() {
            "https" => (),
            "http" if private_http(&stream) => (),
            "http" => {
                return Err("Use HTTPS or a private, loopback, or Tailscale address for HTTP.");
            }
            _ => return Err("Enter the Hub HTTP or HTTPS address."),
        }
        if stream.scheme() == "http" && stream.host_str() == Some("localhost") {
            stream
                .set_host(Some("127.0.0.1"))
                .map_err(|_| "Enter the Hub HTTP or HTTPS address.")?;
        }
        Ok(stream)
    }

    pub fn new(address: &str, secret: &str) -> Result<Self, &'static str> {
        let mut stream = Self::address(address)?;
        if secret.is_empty() || secret.len() > 512 || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("Enter the Hub secret as a token without spaces.");
        }
        stream
            .path_segments_mut()
            .map_err(|_| "Enter the Hub HTTP or HTTPS address.")?
            .pop_if_empty()
            .extend(["api", "stats", "stream"]);
        let mut authorization = HeaderValue::from_str(&format!("Bearer {secret}"))
            .map_err(|_| "Enter the Hub secret as a token without spaces.")?;
        authorization.set_sensitive(true);
        Ok(Self {
            stream,
            authorization,
            upload_limit: UploadLimit::default(),
        })
    }
}

#[cfg(desktop)]
pub(crate) fn network(ip: IpAddr) -> &'static str {
    let lan = match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    };
    match (ip.is_loopback(), lan) {
        (true, _) => "loopback",
        (_, true) => "lan",
        _ => "remote",
    }
}

/// Whether a secret can be found by trying. The app makes longer ones, but an older one that a
/// person typed still works.
pub(crate) fn is_short_secret(secret: &str) -> bool {
    secret.len() < 16
}

fn private_http(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    host == "localhost"
        || host.parse::<Ipv4Addr>().is_ok_and(crate::hub::allowed_bind)
        || host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .and_then(|host| host.parse::<Ipv6Addr>().ok())
            .is_some_and(|ip| ip.is_loopback())
}

pub(crate) async fn read_json<T: DeserializeOwned>(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<T, &'static str> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "The Hub did not provide the report.")?
    {
        if body.len() + chunk.len() > limit {
            return Err("The Hub report was too large.");
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| "The Hub report was invalid.")
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn route_names_the_network_without_the_address() {
        for (address, route) in [
            ("http://localhost:17321", ["loopback", "http"]),
            ("https://localhost", ["loopback", "https"]),
            ("https://[::1]:17321", ["loopback", "https"]),
            ("http://192.168.1.20:17321", ["lan", "http"]),
            ("https://[fd00::1]", ["lan", "https"]),
            ("https://hub.local", ["lan", "https"]),
            ("http://100.64.1.5:17321", ["remote", "http"]),
            ("https://10.example.com", ["remote", "https"]),
        ] {
            assert_eq!(Endpoint::new(address, "token").ok().unwrap().route(), route);
        }
    }
}

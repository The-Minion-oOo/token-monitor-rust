use reqwest::{Url, header::HeaderValue};
use serde::de::DeserializeOwned;
#[cfg(windows)]
use std::net::SocketAddr;
use std::net::{Ipv4Addr, Ipv6Addr};

#[cfg_attr(windows, derive(Clone))]
pub(crate) struct Endpoint {
    pub(crate) stream: Url,
    pub(crate) authorization: HeaderValue,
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

    #[cfg(windows)]
    pub(crate) fn socket(&self) -> Option<SocketAddr> {
        let host = self
            .stream
            .host_str()?
            .trim_matches(['[', ']'])
            .parse()
            .ok()?;
        Some(SocketAddr::new(host, self.stream.port_or_known_default()?))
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
        })
    }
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

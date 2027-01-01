use crate::hub_wire::UploadLimit;
use reqwest::{Url, header::HeaderValue};
use serde::de::DeserializeOwned;
#[cfg(desktop)]
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::net::{Ipv4Addr, Ipv6Addr};
#[cfg(desktop)]
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
#[cfg(desktop)]
use std::time::{Duration, SystemTime};

#[derive(Clone)]
pub(crate) struct Endpoint {
    pub(crate) stream: Url,
    pub(crate) authorization: HeaderValue,
    pub(crate) upload_limit: UploadLimit,
    #[cfg(desktop)]
    second: Option<Arc<Second>>,
}

/// The other address of a Hub, and which of the two is in use. Every copy of the endpoint follows.
#[cfg(desktop)]
struct Second {
    stream: Url,
    chosen: Mutex<Option<Chosen>>,
}

#[cfg(desktop)]
struct Chosen {
    index: usize,
    /// When the Hub was heard there last. This clock also runs while the computer sleeps.
    heard: SystemTime,
    /// The address of this computer that leads there.
    from: Option<IpAddr>,
}

/// A connected Hub is heard every 30 seconds.
#[cfg(desktop)]
const SILENT: Duration = Duration::from_secs(40);

/// Which address of this computer leads to another one. Nothing is sent for it.
#[cfg(desktop)]
fn leads_to(address: &Url) -> Option<IpAddr> {
    let to = Endpoint::socket_of(address)?;
    let any: IpAddr = match to {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect(to).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

#[cfg(desktop)]
impl Second {
    fn chosen(&self) -> MutexGuard<'_, Option<Chosen>> {
        self.chosen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Endpoint {
    pub(crate) fn resource(&self, parts: &[&str]) -> Url {
        #[cfg(desktop)]
        if let Some(second) = &self.second {
            let first = (self.trusts_first()).then(|| Self::resource_at(&self.stream, parts));
            let chosen = match &*second.chosen() {
                Some(chosen) => {
                    let address = [&self.stream, &second.stream][chosen.index];
                    let recent = chosen.heard.elapsed().is_ok_and(|silent| silent < SILENT);
                    let proven = recent && chosen.from == leads_to(address);
                    (proven || chosen.index == 0 && self.trusts_first())
                        .then(|| Self::resource_at(address, parts))
                }
                None => first,
            };
            // Nothing may go out before an address has proven itself. Port 0 can't be reached.
            return chosen.unwrap_or_else(|| {
                let mut nowhere = self.stream.clone();
                let _ = nowhere.set_port(Some(0));
                Self::resource_at(&nowhere, parts)
            });
        }
        Self::resource_at(&self.stream, parts)
    }

    pub(crate) fn resource_at(stream: &Url, parts: &[&str]) -> Url {
        let mut url = stream.clone();
        url.path_segments_mut()
            .expect("a validated HTTP endpoint has a path")
            .pop()
            .pop()
            .extend(parts.iter().copied());
        url
    }

    /// What stands for this Hub, whichever of its addresses is in use.
    pub(crate) fn base(&self) -> Url {
        Self::resource_at(&self.stream, &[])
    }

    /// Differs between two endpoints that don't follow the same choice of an address.
    pub(crate) fn choice(&self) -> usize {
        #[cfg(desktop)]
        let choice = (self.second.as_ref()).map_or(0, |second| Arc::as_ptr(second).addr());
        #[cfg(not(desktop))]
        let choice = 0;
        choice
    }

    /// What the programs on this computer call this Hub, whatever they connect to it for.
    pub(crate) fn hub_name(&self) -> String {
        crate::this_computer::hub_name(&self.base())
    }

    #[cfg(desktop)]
    pub(crate) fn socket(&self) -> Option<SocketAddr> {
        Self::socket_of(&self.stream)
    }

    #[cfg(desktop)]
    pub(crate) fn socket_of(url: &Url) -> Option<SocketAddr> {
        let host = url.host_str()?.trim_matches(['[', ']']).parse().ok()?;
        Some(SocketAddr::new(host, url.port_or_known_default()?))
    }

    /// Adds the other address of the same Hub.
    #[cfg(desktop)]
    pub(crate) fn with_second(mut self, address: &str) -> Result<Self, &'static str> {
        let second = Self::new(
            address,
            std::str::from_utf8(self.secret()).unwrap_or_default(),
        )?;
        // One client serves both, and only plain HTTP always goes past a proxy.
        if [&self.stream, &second.stream].map(Url::scheme) != ["http"; 2] {
            return Err("A second address works only when both start with http://.");
        }
        if self.stream == second.stream {
            return Err("Enter two different addresses, or only one.");
        }
        self.second = Some(Arc::new(Second {
            stream: second.stream,
            chosen: Mutex::default(),
        }));
        Ok(self)
    }

    #[cfg(desktop)]
    pub(crate) fn both(&self) -> Option<[&Url; 2]> {
        Some([&self.stream, &self.second.as_ref()?.stream])
    }

    /// Whether an address is one that other networks use too.
    #[cfg(desktop)]
    pub(crate) fn is_home(&self, address: &Url) -> bool {
        Self::socket_of(address).is_some_and(|address| network(address.ip()) == "lan")
    }

    /// Whether the first address needs no proof, as for a Hub with one address.
    #[cfg(desktop)]
    pub(crate) fn trusts_first(&self) -> bool {
        !self.is_home(&self.stream)
    }

    /// Takes one of two addresses into use, or none. A first address away from home stays in use.
    #[cfg(desktop)]
    pub(crate) fn choose(&self, index: Option<usize>) {
        if let (Some(second), Some(both)) = (&self.second, self.both()) {
            *second.chosen() = index.map(|index| Chosen {
                index,
                heard: SystemTime::now(),
                from: leads_to(both[index]),
            });
        }
    }

    /// The connection to the address in use got something. Returns false if the Hub has to prove
    /// itself again, after a silence or once this computer reaches that address in another way.
    #[cfg(desktop)]
    pub(crate) fn heard(&self) -> bool {
        let (Some(second), Some(both)) = (&self.second, self.both()) else {
            return true;
        };
        let mut chosen = second.chosen();
        let Some(chosen) = chosen.as_mut() else {
            return false;
        };
        let trusted = chosen.index == 0 && self.trusts_first();
        let recent = chosen.heard.elapsed().is_ok_and(|silent| silent < SILENT);
        chosen.heard = SystemTime::now();
        trusted || recent && chosen.from == leads_to(both[chosen.index])
    }

    #[cfg(all(test, desktop))]
    pub(crate) fn change_chosen(&self, heard: SystemTime, from: Option<IpAddr>) {
        let second = self.second.as_ref().unwrap();
        let mut chosen = second.chosen();
        let chosen = chosen.as_mut().unwrap();
        (chosen.heard, chosen.from) = (heard, from);
    }

    /// The network in use, for a Hub with two addresses.
    #[cfg(desktop)]
    pub(crate) fn network_in_use(&self) -> Option<&'static str> {
        let index = self.second.as_ref()?.chosen().as_ref()?.index;
        let address = self.both()?[index];
        match Self::socket_of(address)?.ip() {
            _ if self.is_home(address) => Some("Home network"),
            IpAddr::V4(ip) if !ip.is_loopback() => Some("Tailscale"),
            _ => None,
        }
    }

    #[cfg(desktop)]
    pub(crate) fn secret(&self) -> &[u8] {
        let value = self.authorization.as_bytes();
        value.strip_prefix(b"Bearer ").unwrap_or_default()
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
            #[cfg(desktop)]
            second: None,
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

#[cfg(all(test, desktop))]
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

//! Finds the address at which a Hub with two of them answers, before the secret goes there.

use super::Failure;
use crate::hub::identity::{Challenge, LIMIT};
use crate::hub_endpoint::{Endpoint, read_json};
use reqwest::{Client, Url, header::ACCEPT};
use serde_json::Value;
use std::time::Duration;

/// Uses the first address that answers, or tells why none can be used. A Hub with one address
/// needs no search.
///
/// Another device can have the same address in another network. So the secret goes to an address
/// at home, and to any second one, only after the Hub there has proven that it knows it.
pub(super) async fn find(client: &Client, endpoint: &Endpoint) -> Option<Failure> {
    let [first, second] = endpoint.both()?;
    let [first, second] =
        [(first, endpoint.trusts_first()), (second, false)].map(async |(address, trusted)| {
            match probe(client, endpoint, address).await {
                Ok(proven) if proven || trusted => Ok(()),
                Ok(_) => Err(Failure::Unproven),
                Err(failure) => Err(failure),
            }
        });
    tokio::pin!(first, second);
    let (index, other) = tokio::select! {
        result = &mut first => match result {
            Ok(()) => (0, None),
            Err(failure) => (1, Some((failure, second.await))),
        },
        result = &mut second => match result {
            Ok(()) => (1, None),
            Err(failure) => (0, Some((failure, first.await))),
        },
    };
    let failure = match other {
        None | Some((_, Ok(()))) => {
            endpoint.choose(Some(index));
            return None;
        }
        // An answer says more than silence.
        Some((Failure::Unproven, _) | (_, Err(Failure::Unproven))) => Failure::Unproven,
        Some((failure, Err(_))) => failure,
    };
    endpoint.choose(None);
    Some(failure)
}

/// Whether the Hub at an address has proven that it knows the secret, which is not sent.
async fn probe(client: &Client, endpoint: &Endpoint, address: &Url) -> Result<bool, Failure> {
    let challenge = Challenge::new().ok_or(Failure::Network)?;
    let mut url = Endpoint::resource_at(address, &["health"]);
    url.set_query(Some(&format!("challenge={}", challenge.text())));
    let mut response = client
        .get(url)
        .header(ACCEPT, "application/json")
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|error| Failure::of(&error))?;
    let status = response.status();
    if !status.is_success() {
        return Err(Failure::Server(Some(status.as_u16())));
    }
    let health: Value = read_json(&mut response, LIMIT)
        .await
        .map_err(|_| Failure::Server(None))?;
    let called = Endpoint::socket_of(address);
    Ok(called.is_some_and(|called| challenge.proves(endpoint.secret(), called, &health)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{Hub, HubSettings};
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};

    const SECRET: &str = "synthetic-hub-secret-for-tests-0001";

    fn hub() -> (Hub, SocketAddr) {
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let mut hub = Hub::start(settings).unwrap();
        let second = SocketAddr::from(([127, 0, 0, 2], hub.address.port()));
        hub.open_address(second).unwrap();
        (hub, second)
    }

    fn both(first: SocketAddr, second: SocketAddr, secret: &str) -> Endpoint {
        let [first, second] = [first, second].map(|address| format!("http://{address}"));
        let endpoint = Endpoint::new(&first, secret).unwrap();
        endpoint.with_second(&second).unwrap()
    }

    fn found(endpoint: &Endpoint) -> Option<Failure> {
        let client = Client::builder().no_proxy().build().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(find(&client, endpoint))
    }

    /// Answers each request with a fixed body and returns what came.
    fn stranger(body: &'static str) -> (SocketAddr, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (send, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut request = [0; 2048];
                let size = socket.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..size]).into_owned();
                let size = body.len();
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{body}"
                );
                if send.send(request).is_err() {
                    return;
                }
            }
        });
        (address, requests)
    }

    fn closed() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn the_second_address_is_used_when_the_first_is_gone() {
        let (_hub, second) = hub();
        let endpoint = both(closed(), second, SECRET);
        assert_eq!(endpoint.resource(&["stats"]).host_str(), Some("127.0.0.1"));
        assert_eq!(found(&endpoint), None);
        assert_eq!(endpoint.resource(&["stats"]).host_str(), Some("127.0.0.2"));
        // A copy for another worker follows, and a lost connection ends the choice.
        let copy = endpoint.clone();
        endpoint.choose(None);
        assert_eq!(copy.resource(&["stats"]).host_str(), Some("127.0.0.1"));
        // So does silence, and another way to the same address, as in another network.
        let now = std::time::SystemTime::now();
        let this = Some([127, 0, 0, 1].into());
        for (ago, from, allowed) in [(0, this, true), (41, this, false), (0, None, false)] {
            endpoint.choose(Some(1));
            let real = endpoint.heard();
            assert!(real);
            endpoint.change_chosen(now - Duration::from_secs(ago), from);
            assert_eq!(
                copy.resource(&["stats"]).port() != Some(0),
                allowed,
                "{ago}"
            );
            assert_eq!(endpoint.heard(), from == this);
        }
        assert_eq!(
            found(&both(
                closed(),
                second,
                "another-secret-of-the-same-length-1"
            )),
            Some(Failure::Unproven)
        );
    }

    #[test]
    fn a_stranger_at_an_address_never_gets_the_secret() {
        for body in [
            r#"{"ok":true,"role":"hub"}"#,
            r#"{"ok":true,"identity":{"version":1,"proof":"AAAA"}}"#,
            r#"{"ok":true,"identity":{"version":1,"proof":"jED9tYfpwN5DzUTYcmZ7yrmp367b6TyfYljSPO_Sy5o"}}"#,
        ] {
            let (address, requests) = stranger(body);
            let endpoint = both(closed(), address, SECRET);
            assert_eq!(found(&endpoint), Some(Failure::Unproven), "{body}");
            let request = requests.try_recv().unwrap().to_lowercase();
            assert!(request.starts_with("get /api/health?challenge="));
            assert!(!request.contains(SECRET) && !request.contains("authorization"));
            assert_ne!(
                Endpoint::socket_of(&endpoint.resource(&["stats"])),
                Some(address)
            );
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn a_hub_without_proof_works_at_its_first_address_away_from_home() {
        let (address, _requests) = stranger(r#"{"ok":true,"role":"hub"}"#);
        let endpoint = both(address, closed(), SECRET);
        assert_eq!(found(&endpoint), None);
        assert_eq!(
            Endpoint::socket_of(&endpoint.resource(&["stats"])),
            Some(address)
        );
        // At home another device can have the address, so nothing goes there without proof.
        let home = Endpoint::new("http://192.168.1.23:17321", SECRET).unwrap();
        let home = home.with_second("http://100.64.0.1:17321").unwrap();
        let [first, second] = home.both().unwrap();
        assert!(home.is_home(first) && !home.is_home(second));
        assert_eq!(home.resource(&["stats"]).port(), Some(0));
        home.choose(Some(0));
        assert_eq!(home.resource(&["stats"]).host_str(), Some("192.168.1.23"));
        home.choose(None);
        assert_eq!(home.resource(&["stats"]).port(), Some(0));
    }
}

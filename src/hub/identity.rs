//! Lets a paired phone recognize this Hub at a new address before it sends the secret there.

use axum::http::Uri;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;
#[cfg(desktop)]
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::net::SocketAddr;

/// As long as the secrets this app makes. Anyone may ask for a proof and try secrets against it at
/// home, which is only hopeless with a long one.
const STRONG: usize = 26;
/// 32 bytes in base64url without padding.
const CHALLENGE: usize = 43;

/// Answers the challenge in the address of a health request, or nothing without a proper one.
///
/// `called` is the address of this Hub that the phone called. Another device that passes the
/// challenge on to this Hub gets a proof for this Hub's address and not for its own.
pub(super) fn prove(secret: &[u8], uri: &Uri, called: Option<SocketAddr>) -> Option<Value> {
    let mut fields = uri.query()?.split('&');
    let challenge = fields.find_map(|field| field.strip_prefix("challenge="))?;
    let proper = challenge.len() == CHALLENGE
        && challenge
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !proper || secret.len() < STRONG {
        return None;
    }
    let proof = hmac::sign(&key(secret), signed(challenge, called?).as_bytes());
    Some(json!({"version": 1, "proof": URL_SAFE_NO_PAD.encode(proof)}))
}

fn key(secret: &[u8]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, secret)
}

fn signed(challenge: &str, called: SocketAddr) -> String {
    let address = SocketAddr::new(called.ip().to_canonical(), called.port());
    format!("token-monitor-hub-identity-v1\n{challenge}\n{address}")
}

/// The answer to a health request is small.
#[cfg(desktop)]
pub(crate) const LIMIT: usize = 8 * 1024;

/// What another computer asks a Hub to sign. It is good for one answer.
#[cfg(desktop)]
pub(crate) struct Challenge(String);

#[cfg(desktop)]
impl Challenge {
    pub(crate) fn new() -> Option<Self> {
        let mut bytes = [0; 32];
        SystemRandom::new().fill(&mut bytes).ok()?;
        Some(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    pub(crate) fn text(&self) -> &str {
        &self.0
    }

    /// Whether the health of the Hub called at an address proves that it knows the secret.
    pub(crate) fn proves(&self, secret: &[u8], called: SocketAddr, health: &Value) -> bool {
        let identity = &health["identity"];
        let proof = identity["proof"]
            .as_str()
            .filter(|_| identity["version"] == 1);
        let proof = proof.and_then(|proof| URL_SAFE_NO_PAD.decode(proof).ok());
        secret.len() >= STRONG
            && proof.is_some_and(|proof| {
                hmac::verify(&key(secret), signed(&self.0, called).as_bytes(), &proof).is_ok()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{HubSettings, Server};
    use super::*;
    use std::io::{Read, Write};

    const SECRET: &str = "synthetic-hub-secret-for-tests-0001";
    const CHALLENGE: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

    fn proof(secret: &str, query: &str, address: &str) -> Option<String> {
        let uri = format!("/api/health{query}").parse().unwrap();
        let identity = prove(secret.as_bytes(), &uri, Some(address.parse().unwrap()))?;
        assert_eq!(identity["version"], 1);
        Some(identity["proof"].as_str().unwrap().into())
    }

    #[test]
    fn a_proof_holds_for_one_secret_challenge_and_address() {
        let query = format!("?challenge={CHALLENGE}");
        let at = "192.168.1.23:17321";
        let known = proof(SECRET, &query, at).unwrap();
        // The Android app checks the same example.
        assert_eq!(known, "jED9tYfpwN5DzUTYcmZ7yrmp367b6TyfYljSPO_Sy5o");
        assert_eq!(
            proof(SECRET, &query, "[::ffff:192.168.1.23]:17321").unwrap(),
            known
        );
        for other in [
            proof("synthetic-hub-secret-for-tests-0002", &query, at),
            proof(SECRET, &query.replace("Hh8", "Hh9"), at),
            proof(SECRET, &query, "192.168.1.24:17321"),
            proof(SECRET, &query, "192.168.1.23:17322"),
        ] {
            assert_ne!(other.unwrap(), known);
        }
        assert!(proof(&SECRET[..26], &query, at).is_some());
        assert!(proof(&SECRET[..25], &query, at).is_none());
        for bad in [
            String::new(),
            "?challenge".into(),
            "?challenge=".into(),
            format!("?challenge={}", &CHALLENGE[1..]),
            format!("?challenge={CHALLENGE}A"),
            format!("?challenge={}=", &CHALLENGE[1..]),
            format!("?challenge=%41{}", &CHALLENGE[3..]),
            format!("?other={CHALLENGE}"),
        ] {
            assert_eq!(proof(SECRET, &bad, at), None, "{bad}");
        }
    }

    #[cfg(all(desktop, not(target_os = "macos")))]
    #[test]
    fn each_address_of_a_hub_has_its_own_proof() {
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let mut hub = super::super::Hub::start(settings).unwrap();
        let second = (std::net::Ipv4Addr::new(127, 0, 0, 2), hub.address.port()).into();
        hub.open_address(second).unwrap();
        let ask = |address: SocketAddr| {
            let mut socket = std::net::TcpStream::connect(address)?;
            write!(
                socket,
                "GET /api/health?challenge={CHALLENGE} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
            )?;
            let mut answer = String::new();
            socket.read_to_string(&mut answer)?;
            std::io::Result::Ok(answer)
        };
        let query = format!("?challenge={CHALLENGE}");
        for address in [hub.address, second] {
            let own = proof(SECRET, &query, &address.to_string()).unwrap();
            assert!(ask(address).unwrap().contains(&own), "{address}");
        }
        hub.close_address(second);
        assert!(hub.more_addresses().is_empty());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::net::TcpStream::connect(second).is_ok() {
            assert!(std::time::Instant::now() < end);
        }
        assert!(ask(hub.address).is_ok());
    }

    #[tokio::test]
    async fn health_proves_the_hub_for_the_address_that_was_called() {
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let server = Server::open(settings, true).unwrap();
        let address = server.address().unwrap();
        tokio::spawn(server.serve(std::future::pending()));
        let ask = async |query: String| {
            tokio::task::spawn_blocking(move || {
                let mut socket = std::net::TcpStream::connect(address).unwrap();
                write!(
                    socket,
                    "GET /api/health{query} HTTP/1.1\r\nHost: 192.168.1.23:17321\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                let mut answer = String::new();
                socket.read_to_string(&mut answer).unwrap();
                assert!(answer.starts_with("HTTP/1.1 200") && !answer.contains(SECRET), "{answer}");
                let mut body: Value =
                    serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
                body["now"] = Value::Null;
                body
            })
            .await
            .unwrap()
        };
        let plain = ask(String::new()).await;
        assert!(plain.get("identity").is_none());
        assert_eq!(ask("?challenge=short".into()).await, plain);
        assert_eq!(ask("?challenge=a&challenge=b&&%zz".into()).await, plain);
        let query = format!("?challenge={CHALLENGE}");
        let mut answer = ask(query.clone()).await;
        let identity = answer.as_object_mut().unwrap().remove("identity").unwrap();
        assert_eq!(answer, plain);
        // Not the address in the Host header.
        let expected = proof(SECRET, &query, &address.to_string()).unwrap();
        assert_eq!(identity["proof"], expected);
    }
}

#[cfg(windows)]
mod winhttp;

use crate::outbound::{Policy, Route};
use chrono::{DateTime, Utc};
use reqwest::header::{CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER, SET_COOKIE};
use reqwest::{ClientBuilder, Url};
use std::cell::RefCell;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub(super) const RESPONSE_LIMIT: usize = 128 * 1024;
const TIMEOUT_MS: u32 = 4_000;
/// The longest wait a server can ask for, as in the desktop app.
const MAX_WAIT: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Error {
    Transport,
    Status(u32),
    /// A 429 or 503 that named the time until the next request.
    Wait(Duration),
}

impl Error {
    fn status(status: u32, retry_after: Option<&str>) -> Self {
        let wait = retry_after.and_then(|value| wait(value, Utc::now()));
        match wait.filter(|_| matches!(status, 429 | 503)) {
            Some(wait) => Self::Wait(wait),
            None => Self::Status(status),
        }
    }
}

/// Its answer says how much is left, also when that is nothing.
pub(super) const VERCEL: &str = "ai-gateway.vercel.sh";

/// Whether an answer with this status is one to read.
fn readable(host: &str, status: u32) -> bool {
    status == 200 || status == 402 && host == VERCEL
}

/// `Retry-After` is a number of seconds or a date.
fn wait(value: &str, now: DateTime<Utc>) -> Option<Duration> {
    let value = value.trim();
    let wait = if value.starts_with(|first: char| first.is_ascii_digit()) {
        Duration::try_from_secs_f64(value.parse().ok()?).unwrap_or(MAX_WAIT)
    } else {
        let at = DateTime::parse_from_rfc2822(value).ok()?;
        (at.to_utc() - now).to_std().ok()?
    };
    (!wait.is_zero()).then_some(wait.min(MAX_WAIT))
}

/// Servers that asked for a pause. Until it ends nothing is sent to them, whoever asks.
static PAUSED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

fn unless_paused<T>(
    server: String,
    clock: impl Fn() -> Instant,
    send: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let lock = || PAUSED.lock().expect("Paused servers");
    let now = clock();
    {
        let mut paused = lock();
        paused.retain(|(_, until)| *until > now);
        let waits = paused.iter().filter(|(name, _)| *name == server);
        if let Some(until) = waits.map(|(_, until)| *until).max() {
            return Err(Error::Wait(until - now));
        }
    }
    let result = send();
    if let Err(Error::Wait(wait)) = result {
        lock().push((server, clock() + wait));
    }
    result
}

/// Reads a public feed through the system proxy, without the saved proxy.
pub(super) fn get_public(host: &str, route: &str) -> Result<Vec<u8>, Error> {
    let call = Call {
        host,
        port: 443,
        route,
        method: Method::Get,
        headers: &[],
        response_limit: RESPONSE_LIMIT,
        phase_timeout_ms: TIMEOUT_MS,
        signs: &[],
        cookies: None,
    };
    call.send(&Policy::default())
}

#[derive(Clone, Copy)]
pub(super) enum Auth<'a> {
    Bearer(&'a str, Option<&'a str>),
    ApiKey(&'a str),
}

pub(super) fn get_at(
    host: &str,
    port: u16,
    route: &str,
    auth: Option<Auth<'_>>,
) -> Result<Vec<u8>, Error> {
    match auth {
        Some(Auth::Bearer(key, user)) => {
            let bearer = Zeroizing::new(["Bearer ", key].concat());
            let mut headers = vec![("Authorization", bearer.as_str())];
            headers.extend(user.map(|user| ("New-Api-User", user)));
            request(host, port, route, Method::Get, &headers, RESPONSE_LIMIT)
        }
        Some(Auth::ApiKey(key)) => request(
            host,
            port,
            route,
            Method::Get,
            &[("X-API-Key", key)],
            RESPONSE_LIMIT,
        ),
        None => request(host, port, route, Method::Get, &[], RESPONSE_LIMIT),
    }
}

#[derive(Clone, Copy)]
pub(super) enum Method<'a> {
    Get,
    PostJson(&'a [u8]),
    PostText(&'a [u8]),
}

impl<'a> Method<'a> {
    /// What is sent and its type. A request without a body has neither.
    const fn body(self) -> Option<(&'static str, &'a [u8])> {
        match self {
            Self::Get => None,
            Self::PostJson(data) => Some(("application/json", data)),
            Self::PostText(data) => Some(("text/plain;charset=UTF-8", data)),
        }
    }
}

/// Headers of an answer that say more than its status: a name, its value and the status
/// that counts instead.
pub(super) type Signs = &'static [(&'static str, &'static str, u32)];

pub(super) fn request(
    host: &str,
    port: u16,
    route: &str,
    method: Method<'_>,
    headers: &[(&str, &str)],
    response_limit: usize,
) -> Result<Vec<u8>, Error> {
    request_bounded(
        host,
        port,
        route,
        method,
        headers,
        response_limit,
        TIMEOUT_MS,
    )
}

pub(super) fn request_bounded(
    host: &str,
    port: u16,
    route: &str,
    method: Method<'_>,
    headers: &[(&str, &str)],
    response_limit: usize,
    phase_timeout_ms: u32,
) -> Result<Vec<u8>, Error> {
    let call = Call {
        host,
        port,
        route,
        method,
        headers,
        response_limit,
        phase_timeout_ms,
        signs: &[],
        cookies: None,
    };
    call.unless_paused()
}

/// Asks a website, which can say in a header that a session ended.
pub(super) fn request_page(
    host: &str,
    route: &str,
    method: Method<'_>,
    headers: &[(&str, &str)],
    response_limit: usize,
    signs: Signs,
) -> Result<Vec<u8>, Error> {
    let call = Call {
        host,
        port: 443,
        route,
        method,
        headers,
        response_limit,
        phase_timeout_ms: TIMEOUT_MS,
        signs,
        cookies: None,
    };
    call.unless_paused()
}

/// Asks a website that can hand out its session again. `cookies` gets what the answer sets.
pub(super) fn request_session(
    host: &str,
    route: &str,
    headers: &[(&str, &str)],
    response_limit: usize,
    signs: Signs,
    cookies: &RefCell<Vec<Zeroizing<String>>>,
) -> Result<Vec<u8>, Error> {
    let call = Call {
        host,
        port: 443,
        route,
        method: Method::Get,
        headers,
        response_limit,
        phase_timeout_ms: TIMEOUT_MS,
        signs,
        cookies: Some(cookies),
    };
    call.unless_paused()
}

struct Call<'a> {
    host: &'a str,
    port: u16,
    route: &'a str,
    method: Method<'a>,
    headers: &'a [(&'a str, &'a str)],
    response_limit: usize,
    phase_timeout_ms: u32,
    signs: Signs,
    cookies: Option<&'a RefCell<Vec<Zeroizing<String>>>>,
}

impl Call<'_> {
    fn unless_paused(&self) -> Result<Vec<u8>, Error> {
        let server = format!("{}:{}", self.host.to_ascii_lowercase(), self.port);
        unless_paused(server, Instant::now, || self.send(&super::proxy::policy()))
    }

    #[cfg(not(test))]
    const fn secure(&self) -> bool {
        true
    }

    /// Tests answer from this computer, which has no certificate.
    #[cfg(test)]
    fn secure(&self) -> bool {
        !self.route.starts_with("/plain")
    }

    fn send(&self, policy: &Policy) -> Result<Vec<u8>, Error> {
        if self.headers.iter().any(|(name, value)| {
            name.is_empty()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                || !value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        }) {
            return Err(Error::Transport);
        }
        let scheme = if self.secure() { "https" } else { "http" };
        let url = Url::parse(&format!(
            "{scheme}://{}:{}{}",
            self.host, self.port, self.route
        ))
        .map_err(|_| Error::Transport)?;
        match policy.route(&url) {
            Route::Blocked => Err(Error::Transport),
            #[cfg(windows)]
            Route::Direct => winhttp::send(self, winhttp::DIRECT),
            #[cfg(windows)]
            Route::System => winhttp::send(self, winhttp::SYSTEM),
            #[cfg(not(windows))]
            Route::Direct => self.send_with(policy.client().no_proxy(), url),
            // WinHTTP has no HTTPS or SOCKS proxies, so a chosen proxy uses reqwest.
            _ => self.send_with(policy.client(), url),
        }
    }

    fn send_with(&self, client: ClientBuilder, url: Url) -> Result<Vec<u8>, Error> {
        let phase = Duration::from_millis(self.phase_timeout_ms.into());
        let client = client
            .https_only(self.secure())
            .connect_timeout(phase)
            .read_timeout(phase)
            .timeout(4 * phase)
            .user_agent("Token Monitor Rust")
            .build()
            .map_err(|_| Error::Transport)?;
        let mut request = match self.method.body() {
            None => client.get(url),
            Some((kind, data)) => client
                .post(url)
                .header(CONTENT_TYPE, kind)
                .body(data.to_vec()),
        };
        for (name, value) in self.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::Transport)?;
            let mut value = HeaderValue::from_str(value).map_err(|_| Error::Transport)?;
            value.set_sensitive(true);
            request = request.header(name, value);
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Transport)?
            .block_on(async {
                let mut response = request.send().await.map_err(|_| Error::Transport)?;
                for &(name, value, status) in self.signs {
                    if response.headers().get(name).is_some_and(|own| own == value) {
                        return Err(Error::Status(status));
                    }
                }
                if !readable(self.host, response.status().as_u16().into()) {
                    let after = response.headers().get(RETRY_AFTER);
                    return Err(Error::status(
                        response.status().as_u16().into(),
                        after.and_then(|value| value.to_str().ok()),
                    ));
                }
                if let Some(cookies) = self.cookies {
                    let set = response.headers().get_all(SET_COOKIE).iter();
                    let set = set.filter_map(|value| value.to_str().ok());
                    let set = set.map(|value| Zeroizing::new(value.to_owned()));
                    cookies.borrow_mut().extend(set);
                }
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
                    if body.len() + chunk.len() > self.response_limit {
                        return Err(Error::Transport);
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(body)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn call(host: &str, port: u16) -> Call<'_> {
        Call {
            host,
            port,
            route: "/usage",
            method: Method::Get,
            headers: &[("Authorization", "Bearer fixture-secret")],
            response_limit: RESPONSE_LIMIT,
            phase_timeout_ms: 1_000,
            signs: &[("x-page", "/signed-out", 401)],
            cookies: None,
        }
    }

    /// Returns the first bytes that arrive, then closes the connection.
    fn first_bytes(listener: TcpListener) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut received = vec![0; 1024];
            let length = socket.read(&mut received).unwrap();
            received.truncate(length);
            received
        })
    }

    /// Answers one request with `answer` and returns what arrived.
    fn answer(listener: &TcpListener, answer: &'static str) -> std::thread::JoinHandle<String> {
        let listener = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            while !received.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                received.push(byte[0]);
            }
            socket.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(received).unwrap()
        })
    }

    /// The same call straight to this computer and through a proxy on it.
    fn both_ways(reply: &'static str, check: impl Fn(Result<Vec<u8>, Error>)) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        for (host, policy) in [
            ("127.0.0.1", Policy::default()),
            ("provider.test", Policy::fixed(&address.to_string(), &[])),
        ] {
            let received = answer(&server, reply);
            let call = Call {
                route: "/plain",
                ..call(host, address.port())
            };
            check(call.send(&policy));
            let received = received.join().unwrap().to_ascii_lowercase();
            assert!(received.contains("bearer fixture-secret"));
            // Nothing follows the answer to a second address.
            server.set_nonblocking(true).unwrap();
            assert!(server.accept().is_err());
            server.set_nonblocking(false).unwrap();
        }
    }

    #[test]
    fn a_redirect_is_refused_with_and_without_a_proxy() {
        both_ways(
            "HTTP/1.1 302 Found\r\nLocation: /plain/elsewhere\r\nRetry-After: 9\r\n\
             Set-Cookie: a=b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            |result| assert_eq!(result, Err(Error::Status(302))),
        );
    }

    #[test]
    fn a_requested_wait_arrives_with_and_without_a_proxy() {
        both_ways(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n",
            |result| assert_eq!(result, Err(Error::Wait(Duration::from_secs(120)))),
        );
        both_ways(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            |result| assert_eq!(result, Err(Error::Status(429))),
        );
    }

    #[test]
    fn a_header_can_say_that_the_session_ended() {
        both_ways(
            "HTTP/1.1 200 OK\r\nX-Page: /signed-out\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n",
            |result| assert_eq!(result, Err(Error::Status(401))),
        );
        both_ways(
            "HTTP/1.1 200 OK\r\nX-Page: /\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            |result| assert_eq!(result, Ok(b"ok".to_vec())),
        );
    }

    #[test]
    fn waits_are_seconds_or_dates_and_end_within_an_hour() {
        let now = DateTime::parse_from_rfc3339("2026-03-04T12:00:00Z")
            .unwrap()
            .to_utc();
        for (value, seconds) in [
            ("120", Some(120)),
            (" 7200 ", Some(3600)),
            ("9999999999999999999999", Some(3600)),
            ("Wed, 04 Mar 2026 12:05:00 GMT", Some(300)),
            ("Wed, 04 Mar 2026 11:05:00 GMT", None),
            ("0", None),
            ("-5", None),
            ("soon", None),
            ("", None),
        ] {
            let expected = seconds.map(Duration::from_secs);
            assert_eq!(wait(value, now), expected, "{value}");
        }
        assert_eq!(Error::status(401, Some("60")), Error::Status(401));
        let later = Error::Wait(Duration::from_secs(60));
        assert_eq!(Error::status(503, Some("60")), later);
    }

    #[test]
    fn nothing_is_sent_to_a_server_that_asked_for_a_pause() {
        let start = Instant::now();
        let ask = |server: &str, after, answer| {
            let mut sent = false;
            let clock = || start + Duration::from_millis(after);
            let answer = unless_paused(server.into(), clock, || {
                sent = true;
                answer
            });
            (sent, answer)
        };
        let wait = |millis| Err(Error::Wait(Duration::from_millis(millis)));
        assert_eq!(ask("paused.test:443", 0, wait(1000)), (true, wait(1000)));
        assert_eq!(ask("other.test:443", 1, Ok(())), (true, Ok(())));
        assert_eq!(ask("paused.test:443", 990, Ok(())), (false, wait(10)));
        assert_eq!(ask("paused.test:443", 1000, Ok(())), (true, Ok(())));
    }

    #[test]
    fn provider_requests_tunnel_through_the_proxy_and_loopback_stays_direct() {
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let policy = Policy::fixed(&proxy.local_addr().unwrap().to_string(), &[]);
        let received = first_bytes(proxy.try_clone().unwrap());
        assert!(call("provider.test", 443).send(&policy).is_err());
        let received = String::from_utf8(received.join().unwrap()).unwrap();
        assert!(received.starts_with("CONNECT provider.test:443 "));
        assert!(!received.contains("fixture-secret") && !received.contains("/usage"));

        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = target.local_addr().unwrap().port();
        let received = first_bytes(target);
        assert!(call("127.0.0.1", port).send(&policy).is_err());
        // A TLS handshake record, sent straight to the target.
        assert_eq!(received.join().unwrap()[0], 0x16);
        proxy.set_nonblocking(true).unwrap();
        assert!(proxy.accept().is_err());
        assert!(call("provider.test", 443).send(&Policy::blocked()).is_err());
    }
}

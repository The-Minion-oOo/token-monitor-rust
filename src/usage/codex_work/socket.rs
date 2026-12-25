//! A WebSocket client over any connection, with only what the app server needs.

use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::header::{CONNECTION, HeaderMap, HeaderValue, UPGRADE};
use reqwest::{Client, StatusCode, Upgraded};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout, timeout_at};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};

/// A page of a hundred tasks stays far below this.
const MESSAGE_LIMIT: usize = 16 * 1024 * 1024;

const TEXT: u8 = 1;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

fn broken() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// What the server has to answer to a key.
fn accepted(key: &str) -> String {
    let text = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut hash = [0_u8; 20];
    // Both buffers have the length that goes with them. A failure leaves zeros, which no
    // server answers.
    unsafe {
        BCryptHash(
            BCRYPT_SHA1_ALG_HANDLE,
            std::ptr::null(),
            0,
            text.as_ptr(),
            text.len() as u32,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    STANDARD.encode(hash)
}

/// Opens a WebSocket. The headers can hold a sign-in, so no error tells more than its kind, which
/// is `PermissionDenied` for a sign-in that the server refused.
pub(super) async fn connect(
    client: &Client,
    url: &str,
    headers: HeaderMap,
) -> io::Result<Socket<Upgraded>> {
    let failed = |_| io::Error::from(io::ErrorKind::NotConnected);
    let key = STANDARD.encode(uuid::Uuid::new_v4().as_bytes());
    let request = client
        .get(url)
        .headers(headers)
        .header(CONNECTION, HeaderValue::from_static("Upgrade"))
        .header(UPGRADE, HeaderValue::from_static("websocket"))
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", &key);
    let response = request.send().await.map_err(failed)?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let answer = response.headers().get("Sec-WebSocket-Accept");
    if response.status() != StatusCode::SWITCHING_PROTOCOLS
        || answer.is_none_or(|answer| answer.as_bytes() != accepted(&key).as_bytes())
    {
        return Err(io::ErrorKind::ConnectionRefused.into());
    }
    Ok(Socket::new(response.upgrade().await.map_err(failed)?))
}

pub(super) struct Socket<S> {
    stream: S,
    received: Vec<u8>,
    /// The parts of a message that isn't complete yet.
    message: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Socket<S> {
    pub(super) fn new(stream: S) -> Self {
        Self {
            stream,
            received: Vec::new(),
            message: Vec::new(),
        }
    }

    pub(super) async fn send(&mut self, text: &str) -> io::Result<()> {
        self.write(TEXT, text.as_bytes()).await
    }

    async fn write(&mut self, kind: u8, data: &[u8]) -> io::Result<()> {
        let random = uuid::Uuid::new_v4().into_bytes();
        let mask = [random[0], random[1], random[2], random[3]];
        let mut frame = head(0x80 | kind, 0x80, data.len());
        frame.extend(mask);
        frame.extend(data.iter().zip(mask.iter().cycle()).map(|(a, b)| a ^ b));
        let written = async {
            self.stream.write_all(&frame).await?;
            self.stream.flush().await
        };
        // A part of a frame can be out by then, so the connection is of no more use.
        timeout(super::observer::ANSWER, written).await?
    }

    /// The next message, or `None` when none came until then. Nothing that already came is lost.
    pub(super) async fn receive(&mut self, until: Instant) -> io::Result<Option<Vec<u8>>> {
        loop {
            while let Some((last, kind, data)) = self.frame()? {
                match kind {
                    CLOSE => return Err(io::ErrorKind::ConnectionAborted.into()),
                    PING => self.write(PONG, &data).await?,
                    PONG => {}
                    _ => {
                        self.message.extend(data);
                        if self.message.len() > MESSAGE_LIMIT {
                            return Err(broken());
                        }
                        if last {
                            return Ok(Some(std::mem::take(&mut self.message)));
                        }
                    }
                }
            }
            match timeout_at(until, self.stream.read_buf(&mut self.received)).await {
                Err(_) => return Ok(None),
                Ok(Ok(0)) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => read?,
            };
        }
    }

    /// Takes a complete frame out of what was received: whether it ends its message, its kind
    /// and its data.
    fn frame(&mut self) -> io::Result<Option<(bool, u8, Vec<u8>)>> {
        let &[first, second, ..] = self.received.as_slice() else {
            return Ok(None);
        };
        // A server never masks, and no extension was asked for.
        if first & 0x70 != 0 || second & 0x80 != 0 {
            return Err(broken());
        }
        let (size, start) = match second {
            126 => (2, 4),
            127 => (8, 10),
            _ => (0, 2),
        };
        let Some(length) = self.received.get(2..2 + size) else {
            return Ok(None);
        };
        let length = if size == 0 {
            usize::from(second)
        } else {
            let whole = length
                .iter()
                .fold(0, |whole, &byte| whole << 8 | u64::from(byte));
            usize::try_from(whole).unwrap_or(usize::MAX)
        };
        if length > MESSAGE_LIMIT {
            return Err(broken());
        }
        if self.received.len() < start + length {
            return Ok(None);
        }
        let data = self.received[start..start + length].to_vec();
        self.received.drain(..start + length);
        Ok(Some((first & 0x80 != 0, first & 0x0f, data)))
    }
}

/// The start of a frame, up to its length.
fn head(first: u8, masked: u8, length: usize) -> Vec<u8> {
    let mut head = vec![first];
    match length {
        0..126 => head.push(masked | length as u8),
        126..0x1_0000 => {
            head.push(masked | 126);
            head.extend((length as u16).to_be_bytes());
        }
        _ => {
            head.push(masked | 127);
            head.extend((length as u64).to_be_bytes());
        }
    }
    head
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::DuplexStream;

    /// The server's end of a connection.
    pub(in crate::usage::codex_work) struct Server<S>(pub S);

    impl<S: AsyncRead + AsyncWrite + Unpin> Server<S> {
        pub(in crate::usage::codex_work) async fn send(&mut self, first: u8, data: &[u8]) {
            let mut frame = head(first, 0, data.len());
            frame.extend(data);
            self.0.write_all(&frame).await.unwrap();
        }

        pub(in crate::usage::codex_work) async fn receive(&mut self) -> Option<(u8, Vec<u8>)> {
            let first = self.0.read_u8().await.ok()?;
            let second = self.0.read_u8().await.ok()?;
            assert_eq!(second & 0x80, 0x80, "a client masks every frame");
            let length = match second & 0x7f {
                126 => self.0.read_u16().await.ok()?.into(),
                127 => self.0.read_u64().await.ok()?,
                length => length.into(),
            };
            let mut mask = [0; 4];
            self.0.read_exact(&mut mask).await.ok()?;
            let mut data = vec![0; length as usize];
            self.0.read_exact(&mut data).await.ok()?;
            for (byte, mask) in data.iter_mut().zip(mask.iter().cycle()) {
                *byte ^= mask;
            }
            Some((first, data))
        }
    }

    fn pair() -> (Socket<DuplexStream>, Server<DuplexStream>) {
        let (near, far) = tokio::io::duplex(1024 * 1024);
        (Socket::new(near), Server(far))
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_millis(200)
    }

    #[tokio::test]
    async fn messages_arrive_whole_in_any_length_and_number_of_parts() {
        let (mut socket, mut server) = pair();
        for length in [0, 125, 126, 65_535, 65_536] {
            let text = "a".repeat(length);
            socket.send(&text).await.unwrap();
            assert_eq!(server.receive().await.unwrap(), (0x81, text.clone().into()));
            server.send(0x81, text.as_bytes()).await;
            assert_eq!(socket.receive(soon()).await.unwrap(), Some(text.into()));
        }
        server.send(TEXT, b"one ").await;
        server.send(0x80 | PING, b"still there?").await;
        assert_eq!(socket.receive(soon()).await.unwrap(), None);
        assert_eq!(
            server.receive().await.unwrap(),
            (0x80 | PONG, b"still there?".into())
        );
        server.send(0x80, b"message").await;
        let whole = socket.receive(soon()).await.unwrap();
        assert_eq!(whole.unwrap(), b"one message");
        server.send(0x80 | CLOSE, &[]).await;
        assert!(socket.receive(soon()).await.is_err());
    }

    #[tokio::test]
    async fn a_server_that_reads_nothing_holds_nobody_up() {
        let (near, far) = tokio::io::duplex(64);
        let (mut socket, mut server) = (Socket::new(near), Server(far));
        let served = tokio::spawn(async move {
            // Its pings are answered, and nobody takes the answers.
            for _ in 0..20 {
                server.send(0x80 | PING, &[1; 40]).await;
            }
            server
        });
        let wait = tokio::time::timeout(Duration::from_secs(5), socket.receive(soon()));
        assert!(wait.await.expect("the answer has no limit").is_err());
        served.abort();
    }

    #[tokio::test]
    async fn a_broken_or_endless_message_ends_the_connection() {
        for frame in [
            &[0x81, 0x81, 0, 0, 0, 0, 1][..],
            &[0xc1, 0],
            &[0x81, 127, 0, 0, 0, 1, 0, 0, 0, 0],
        ] {
            let (mut socket, mut server) = pair();
            server.0.write_all(frame).await.unwrap();
            assert!(socket.receive(soon()).await.is_err(), "{frame:?}");
        }
    }

    #[tokio::test]
    async fn a_refused_sign_in_is_told_apart_from_other_answers() {
        for (status, kind) in [
            ("401 Unauthorized", io::ErrorKind::PermissionDenied),
            ("403 Forbidden", io::ErrorKind::ConnectionRefused),
            ("503 Unavailable", io::ErrorKind::ConnectionRefused),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.unwrap());
                }
                let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n");
                stream.write_all(answer.as_bytes()).await.unwrap();
            });
            let client = Client::builder().no_proxy().build().unwrap();
            let refused = connect(&client, &url, HeaderMap::new()).await.err();
            assert_eq!(refused.unwrap().kind(), kind, "{status}");
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn only_a_server_that_answers_the_key_is_accepted() {
        // The example of RFC 6455.
        assert_eq!(
            accepted("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        for honest in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.unwrap());
                }
                let request = String::from_utf8(request).unwrap();
                let lower = request.to_lowercase();
                let at = lower.find("sec-websocket-key: ").unwrap() + 19;
                let key = if honest {
                    &request[at..at + 24]
                } else {
                    "other"
                };
                let answer = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    accepted(key)
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
                let mut server = Server(stream);
                let received = server.receive().await;
                (lower, received)
            });
            let client = Client::builder().no_proxy().build().unwrap();
            let mut headers = HeaderMap::new();
            headers.insert("sec-websocket-protocol", HeaderValue::from_static("a, b"));
            let socket = connect(&client, &url, headers).await;
            assert_eq!(socket.is_ok(), honest);
            if let Ok(mut socket) = socket {
                socket.send("hello").await.unwrap();
                let (request, received) = server.await.unwrap();
                assert!(request.contains("\r\nsec-websocket-protocol: a, b\r\n"));
                assert_eq!(received.unwrap().1, b"hello");
            }
        }
    }
}

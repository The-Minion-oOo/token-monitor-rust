use super::Activity;
use serde_json::{Value, json};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

#[cfg(windows)]
mod windows;

const LIMIT: usize = 64 * 1024;
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

#[cfg(windows)]
type Connection = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type Connection = tokio::net::UnixStream;

#[derive(Clone, Copy)]
pub(super) enum Endpoint {
    Desktop,
    Fixture(Uuid),
    Disabled,
}

impl Endpoint {
    pub(super) fn for_mode(benchmark: bool) -> Self {
        if !benchmark {
            return Self::Desktop;
        }
        std::env::var("TOKEN_MONITOR_DISCORD_FIXTURE")
            .ok()
            .and_then(|value| value.parse().ok())
            .map_or(Self::Disabled, Self::Fixture)
    }

    pub(super) async fn connect(self) -> io::Result<Rpc<Connection>> {
        let connection = match self {
            Self::Desktop => connect_desktop().await?,
            Self::Fixture(id) => connect_fixture(id).await?,
            Self::Disabled => return Err(io::ErrorKind::NotFound.into()),
        };
        Ok(Rpc::new(connection))
    }
}

#[cfg(windows)]
async fn connect_desktop() -> io::Result<Connection> {
    for index in 0..10 {
        if let Ok(pipe) = windows::connect(&format!(r"\\?\pipe\discord-ipc-{index}")) {
            return Ok(pipe);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(windows)]
async fn connect_fixture(id: Uuid) -> io::Result<Connection> {
    windows::connect(&format!(
        r"\\.\pipe\token-monitor-rust-discord-fixture-{id}"
    ))
}

#[cfg(unix)]
async fn connect_unix(path: &std::path::Path) -> io::Result<Connection> {
    let socket = tokio::net::UnixStream::connect(path).await?;
    if socket.peer_cred()?.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(socket)
}

#[cfg(unix)]
async fn connect_desktop() -> io::Result<Connection> {
    use std::path::PathBuf;
    let mut roots = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        roots.push(runtime.join("app/com.discordapp.Discord"));
        roots.push(runtime);
    }
    for variable in ["TMPDIR", "TMP", "TEMP"] {
        if let Some(root) = std::env::var_os(variable)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            roots.push(root);
        }
    }
    roots.push(PathBuf::from("/tmp"));
    for root in roots {
        for index in 0..10 {
            if let Ok(socket) = connect_unix(&root.join(format!("discord-ipc-{index}"))).await {
                return Ok(socket);
            }
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(unix)]
async fn connect_fixture(id: Uuid) -> io::Result<Connection> {
    connect_unix(&std::path::Path::new("/tmp").join(format!("tm-discord-fixture-{id}"))).await
}

pub(super) struct Frame {
    opcode: u32,
    bytes: Vec<u8>,
}

pub(super) struct Rpc<T> {
    io: T,
    buffered: Vec<u8>,
}

impl<T: AsyncRead + AsyncWrite + Unpin> Rpc<T> {
    fn new(io: T) -> Self {
        Self {
            io,
            buffered: Vec::new(),
        }
    }

    pub(super) async fn read(&mut self) -> io::Result<Frame> {
        loop {
            if let Some(header) = self.buffered.get(..8) {
                let opcode = u32::from_le_bytes(header[..4].try_into().unwrap());
                let size = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
                if size > LIMIT {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if self.buffered.len() >= size + 8 {
                    let bytes = self.buffered[8..size + 8].to_vec();
                    self.buffered.drain(..size + 8);
                    return Ok(Frame { opcode, bytes });
                }
            }
            // Each read is cancellation-safe. Keep received bytes when a new activity arrives.
            let mut chunk = [0; 4096];
            let count = self.io.read(&mut chunk).await?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.buffered.extend_from_slice(&chunk[..count]);
        }
    }

    async fn write(&mut self, opcode: u32, bytes: &[u8]) -> io::Result<()> {
        let size = u32::try_from(bytes.len()).map_err(io::Error::other)?;
        self.io.write_all(&opcode.to_le_bytes()).await?;
        self.io.write_all(&size.to_le_bytes()).await?;
        self.io.write_all(bytes).await
    }

    async fn send(&mut self, opcode: u32, value: Value) -> io::Result<()> {
        self.write(
            opcode,
            &serde_json::to_vec(&value).map_err(io::Error::other)?,
        )
        .await
    }

    pub(super) async fn handle(&mut self, frame: Frame) -> io::Result<Option<Value>> {
        match frame.opcode {
            FRAME => serde_json::from_slice(&frame.bytes)
                .map(Some)
                .map_err(io::Error::other),
            PING => {
                self.write(PONG, &frame.bytes).await?;
                Ok(None)
            }
            PONG => Ok(None),
            CLOSE => Err(io::ErrorKind::ConnectionAborted.into()),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    async fn receive(&mut self) -> io::Result<Value> {
        loop {
            let incoming = self.read().await?;
            if let Some(frame) = self.handle(incoming).await? {
                return Ok(frame);
            }
        }
    }

    pub(super) async fn handshake(&mut self, application: u64) -> io::Result<()> {
        self.send(
            HANDSHAKE,
            json!({ "v": 1, "client_id": application.to_string() }),
        )
        .await?;
        let reply = self.receive().await?;
        if reply["cmd"] == "DISPATCH" && reply["evt"] == "READY" {
            Ok(())
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }

    pub(super) async fn activity(&mut self, activity: Option<&Activity>) -> io::Result<()> {
        let pid = std::process::id();
        let args = activity.map_or_else(
            || json!({"pid":pid}),
            |activity| json!({"pid":pid,"activity":activity}),
        );
        let nonce = Uuid::new_v4().to_string();
        self.send(
            FRAME,
            json!({"cmd":"SET_ACTIVITY","args":args,"nonce":nonce}),
        )
        .await?;
        loop {
            let reply = self.receive().await?;
            if reply["nonce"] == nonce {
                return if reply["evt"] == "ERROR" || reply["cmd"] != "SET_ACTIVITY" {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(())
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::duplex;
    use tokio::time::timeout;

    #[tokio::test]
    async fn partial_headers_survive_cancellation_and_oversized_frames_are_rejected() {
        let (mut peer, client) = duplex(128);
        let mut rpc = Rpc::new(client);
        peer.write_all(&FRAME.to_le_bytes()[..2]).await.unwrap();
        assert!(
            timeout(Duration::from_millis(10), rpc.read())
                .await
                .is_err()
        );
        peer.write_all(&FRAME.to_le_bytes()[2..]).await.unwrap();
        peer.write_all(&2_u32.to_le_bytes()).await.unwrap();
        peer.write_all(b"{}").await.unwrap();
        let frame = rpc.read().await.unwrap();
        assert_eq!(
            (frame.opcode, frame.bytes.as_slice()),
            (FRAME, b"{}".as_slice())
        );
        peer.write_all(&FRAME.to_le_bytes()).await.unwrap();
        peer.write_all(&((LIMIT + 1) as u32).to_le_bytes())
            .await
            .unwrap();
        assert!(rpc.read().await.is_err());
    }

    #[tokio::test]
    async fn handshake_handles_ping_and_activity_clear_sends_only_the_pid() {
        let (peer, client) = duplex(1024);
        let service = tokio::spawn(async move {
            let mut peer = Rpc::new(peer);
            let frame = peer.read().await.unwrap();
            assert_eq!(frame.opcode, HANDSHAKE);
            assert_eq!(
                serde_json::from_slice::<Value>(&frame.bytes).unwrap(),
                json!({"v": 1, "client_id": "1"})
            );
            peer.write(PING, b"local ping").await.unwrap();
            let pong = peer.read().await.unwrap();
            assert_eq!(
                (pong.opcode, pong.bytes.as_slice()),
                (PONG, b"local ping".as_slice())
            );
            peer.send(
                FRAME,
                json!({"cmd":"DISPATCH","evt":"READY","data":{"user":{"name":"generated"}}}),
            )
            .await
            .unwrap();
            let mut nonces = Vec::new();
            for should_publish in [true, false] {
                let frame = peer.read().await.unwrap();
                assert_eq!(frame.opcode, FRAME);
                let value: Value = serde_json::from_slice(&frame.bytes).unwrap();
                assert_eq!(value["cmd"], "SET_ACTIVITY");
                let nonce = value["nonce"].as_str().unwrap();
                nonces.push(nonce.to_owned());
                let expected = if should_publish {
                    json!({"pid":std::process::id(),"activity":{
                        "type":0,
                        "details":"350 tokens today",
                        "timestamps":{"start":1735689600000_i64},
                        "buttons":[{"label":"View on GitHub","url":"https://github.com/The-Minion-oOo/token-monitor-rust"}],
                    }})
                } else {
                    json!({"pid":std::process::id()})
                };
                assert_eq!(value["args"], expected);
                peer.send(FRAME, json!({"cmd":"SET_ACTIVITY","nonce":"unrelated"}))
                    .await
                    .unwrap();
                peer.send(FRAME, json!({"cmd":"SET_ACTIVITY","nonce":nonce}))
                    .await
                    .unwrap();
            }
            assert_ne!(nonces[0], nonces[1]);
        });
        let mut rpc = Rpc::new(client);
        timeout(Duration::from_secs(1), async {
            rpc.handshake(1).await.unwrap();
            let activity = Activity {
                kind: 0,
                details: "350 tokens today".into(),
                state: None,
                timestamps: None,
                buttons: None,
            }
            .running_since(1735689600000);
            rpc.activity(Some(&activity)).await.unwrap();
            rpc.activity(None).await.unwrap();
            service.await.unwrap();
        })
        .await
        .unwrap();
    }
}

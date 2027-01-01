//! Closes Hub connections that stop making progress and caps how many are open.
//! `axum::serve` has no header, idle or write timeout of its own.

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use std::future::poll_fn;
use std::io::{self, IoSlice};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{Instant, Sleep};

const MAX_CONNECTIONS: usize = 512;
// A client that never sends anything gives its slot back sooner.
const FIRST_BYTE_WAIT: Duration = Duration::from_secs(10);
// Streams write a heartbeat every 30 seconds, so a healthy one never gets here.
const PROGRESS_WAIT: Duration = Duration::from_secs(75);

/// Opens or closes another address of a running Hub.
#[cfg_attr(not(desktop), expect(dead_code))]
pub(super) enum Change {
    Open(std::net::TcpListener),
    Close(SocketAddr),
}

pub(super) struct Bounded {
    inner: TcpListener,
    /// The other addresses. All share the slots.
    more: Vec<TcpListener>,
    changes: mpsc::UnboundedReceiver<Change>,
    /// Which address is asked first, so that a busy one doesn't hold up the others.
    turn: usize,
    slots: Arc<Semaphore>,
    wait: Duration,
}

impl Bounded {
    pub(super) fn new(inner: TcpListener) -> (Self, mpsc::UnboundedSender<Change>) {
        let (sender, changes) = mpsc::unbounded_channel();
        let listener = Self {
            inner,
            more: Vec::new(),
            changes,
            turn: 0,
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            wait: PROGRESS_WAIT,
        };
        (listener, sender)
    }

    fn change(&mut self, change: Change) {
        match change {
            Change::Open(listener) => {
                let ready = listener.set_nonblocking(true);
                if let Ok(listener) = ready.and_then(|()| TcpListener::from_std(listener)) {
                    self.more.push(listener);
                }
            }
            Change::Close(address) => self
                .more
                .retain(|listener| listener.local_addr().is_ok_and(|open| open != address)),
        }
    }

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<(TcpStream, SocketAddr)>> {
        while let Poll::Ready(Some(change)) = self.changes.poll_recv(cx) {
            self.change(change);
        }
        let count = self.more.len() + 1;
        for step in 0..count {
            let index = (self.turn + step) % count;
            let listener = self.more.get(index).unwrap_or(&self.inner);
            if let Poll::Ready(result) = listener.poll_accept(cx) {
                self.turn = index + 1;
                return Poll::Ready(result);
            }
        }
        Poll::Pending
    }

    /// The next connection on any address. Axum treats errors of one address in the same way.
    async fn next(&mut self) -> (TcpStream, SocketAddr) {
        use io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
        loop {
            match poll_fn(|cx| self.poll_next(cx)).await {
                Ok(connection) => return connection,
                Err(error) => {
                    let kind = error.kind();
                    if ![ConnectionAborted, ConnectionRefused, ConnectionReset].contains(&kind) {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }
    }
}

impl Listener for Bounded {
    type Io = Connection;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Connection, SocketAddr) {
        // At the cap, new clients wait in the system backlog.
        let slot = Arc::clone(&self.slots)
            .acquire_owned()
            .await
            .expect("the connection semaphore is never closed");
        let (socket, address) = self.next().await;
        // Linux can keep retrying unacknowledged heartbeats for 15 minutes.
        #[cfg(target_os = "linux")]
        let _ = socket2::SockRef::from(&socket).set_tcp_user_timeout(Some(self.wait));
        let connection = Connection {
            socket,
            wait: self.wait,
            deadline: Box::pin(tokio::time::sleep(self.wait.min(FIRST_BYTE_WAIT))),
            replied: true,
            _slot: slot,
        };
        (connection, address)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
}

/// The address of this Hub that a client called, and the one of the client.
#[derive(Clone)]
#[cfg_attr(not(desktop), expect(dead_code))]
pub(super) struct LocalAddress(pub(super) Option<SocketAddr>, pub(super) Option<SocketAddr>);

impl Connected<IncomingStream<'_, Bounded>> for LocalAddress {
    fn connect_info(stream: IncomingStream<'_, Bounded>) -> Self {
        let socket = &stream.io().socket;
        Self(socket.local_addr().ok(), socket.peer_addr().ok())
    }
}

/// The deadline restarts on every write and on the first read of each request.
/// Later reads leave it alone, so a slowly sent request cannot hold a connection.
pub(super) struct Connection {
    socket: TcpStream,
    wait: Duration,
    deadline: Pin<Box<Sleep>>,
    replied: bool,
    _slot: OwnedSemaphorePermit,
}

impl Connection {
    fn restart(&mut self) {
        self.deadline.as_mut().reset(Instant::now() + self.wait);
    }

    fn expired<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        self.deadline
            .as_mut()
            .poll(cx)
            .map(|()| Err(io::ErrorKind::TimedOut.into()))
    }

    fn wrote(
        &mut self,
        cx: &mut Context<'_>,
        result: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        if result.is_pending() {
            return self.expired(cx);
        }
        self.replied = true;
        self.restart();
        result
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.socket).poll_read(cx, buffer);
        if result.is_pending() {
            return self.expired(cx);
        }
        if std::mem::take(&mut self.replied) {
            self.restart();
        }
        result
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write(cx, bytes);
        self.wrote(cx, result)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write_vectored(cx, bytes);
        self.wrote(cx, result)
    }

    fn is_write_vectored(&self) -> bool {
        self.socket.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{HubSettings, MAX_SUBSCRIBERS, Server};
    use super::*;
    use axum::{Router, body::Body, routing::get};
    use std::convert::Infallible;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{sleep, timeout};

    const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";
    const LIMIT: Duration = Duration::from_secs(10);

    async fn serve(connections: usize, wait: Duration) -> (SocketAddr, Arc<Semaphore>) {
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = inner.local_addr().unwrap();
        let slots = Arc::new(Semaphore::new(connections));
        let (mut listener, _) = Bounded::new(inner);
        listener.slots = Arc::clone(&slots);
        listener.wait = wait;
        let flood = || async {
            let chunk = Ok::<_, Infallible>(vec![0u8; 64 * 1024]);
            Body::from_stream(tokio_stream::iter(std::iter::repeat(chunk)))
        };
        let router = Router::new()
            .route("/", get(|| async { "ok" }))
            .route("/flood", get(flood));
        tokio::spawn(async move { axum::serve(listener, router).await });
        (address, slots)
    }

    async fn closed(socket: &mut (impl AsyncRead + Unpin)) {
        let mut rest = Vec::new();
        // Windows can report the close as a reset.
        let _ = timeout(LIMIT, socket.read_to_end(&mut rest)).await.unwrap();
    }

    async fn all_free(slots: &Semaphore, count: usize) {
        timeout(LIMIT, async {
            while slots.available_permits() < count {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn silent_slow_idle_and_stalled_clients_are_closed() {
        let (address, slots) = serve(4, Duration::from_secs(1)).await;
        let connect = || async { TcpStream::connect(address).await.unwrap() };

        let mut silent = connect().await;
        closed(&mut silent).await;

        let (mut reads, mut writes) = connect().await.into_split();
        let drip = tokio::spawn(async move {
            writes.write_all(b"GET / HTTP/1.1\r\nX-Slow: ").await?;
            loop {
                writes.write_all(b"a").await?;
                sleep(Duration::from_millis(50)).await;
            }
            #[allow(unreachable_code)]
            io::Result::Ok(())
        });
        closed(&mut reads).await;
        drip.abort();

        let mut idle = connect().await;
        for _ in 0..3 {
            sleep(Duration::from_millis(200)).await;
            idle.write_all(REQUEST).await.unwrap();
            let mut reply = [0; 1024];
            let count = idle.read(&mut reply).await.unwrap();
            assert!(reply[..count].starts_with(b"HTTP/1.1 200"));
        }
        closed(&mut idle).await;

        let mut stalled = connect().await;
        stalled
            .write_all(b"GET /flood HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        stalled.readable().await.unwrap();
        // The listener holds a slot for the next client.
        assert_eq!(slots.available_permits(), 2);
        all_free(&slots, 3).await;
    }

    #[tokio::test]
    async fn a_full_hub_serves_the_next_client_after_one_leaves() {
        let (address, _) = serve(1, LIMIT).await;
        let first = TcpStream::connect(address).await.unwrap();
        // The first connection is accepted before the second one arrives.
        sleep(Duration::from_millis(100)).await;
        let mut second = TcpStream::connect(address).await.unwrap();
        second.write_all(REQUEST).await.unwrap();
        let mut reply = [0; 1024];
        assert!(
            timeout(Duration::from_millis(300), second.read(&mut reply))
                .await
                .is_err()
        );
        drop(first);
        let count = timeout(LIMIT, second.read(&mut reply))
            .await
            .unwrap()
            .unwrap();
        assert!(reply[..count].starts_with(b"HTTP/1.1 200"));
    }

    #[tokio::test]
    async fn active_streams_outlive_the_limit_and_dead_ones_free_their_slot() {
        let settings = HubSettings::new("127.0.0.1:0", "test-hub-token".into()).unwrap();
        let mut server = Server::open(settings, true).unwrap();
        server.listener.wait = Duration::from_secs(1);
        let address = server.address().unwrap();
        let latest = server.state.latest.clone();
        let subscribers = Arc::clone(&server.state.subscribers);
        tokio::spawn(server.serve(std::future::pending()));

        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"GET /api/stats/stream HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test-hub-token\r\n\r\n")
            .await
            .unwrap();
        let mut reply = vec![0; 64 * 1024];
        for sent in 2..12 {
            let count = timeout(LIMIT, stream.read(&mut reply))
                .await
                .unwrap()
                .unwrap();
            assert_ne!(count, 0);
            assert_eq!(subscribers.available_permits(), MAX_SUBSCRIBERS - 1);
            sleep(Duration::from_millis(200)).await;
            // Only a newer update goes out.
            latest.send_modify(|latest| {
                let frame = latest.frame.as_ref().unwrap();
                let stats = serde_json::json!({ "sent": sent });
                let mut update =
                    crate::hub_stream::StreamUpdate::new(&stats, chrono::Utc::now(), None);
                update.revision = frame.update.revision + 1;
                latest.frame = Some(Arc::new(crate::hub::Frame {
                    day: frame.day,
                    published: Arc::clone(&frame.published),
                    update,
                }));
            });
        }
        closed(&mut stream).await;
        all_free(&subscribers, MAX_SUBSCRIBERS).await;
    }
}

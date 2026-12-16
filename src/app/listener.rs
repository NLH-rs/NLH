//! Bound socket resources before HTTP parsing and request admission. An
//! upgraded socket retains its permit until the WebSocket is dropped.
use std::{
    collections::HashMap,
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use axum::serve::Listener;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Sleep, sleep},
};

use crate::{
    api::network_ip,
    config::{Config, IpNet},
};

pub(super) struct Limited {
    listener: TcpListener,
    slots: Arc<Semaphore>,
    idle: Duration,
    /// Open connections per client address; an entry exists only while it is
    /// above zero, so the map is bounded by `max_tcp_connections`.
    per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
    max_per_ip: usize,
    proxies: Vec<IpNet>,
}

/// One connection counted against its address; released on drop.
struct IpSlot {
    ip: IpAddr,
    per_ip: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        let mut per_ip = self.per_ip.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(open) = per_ip.get_mut(&self.ip) {
            *open = open.saturating_sub(1);
            if *open == 0 {
                per_ip.remove(&self.ip);
            }
        }
    }
}

impl Limited {
    /// Counts a connection from `peer` unless its address holds too many.
    /// Trusted proxies carry many clients and are not counted.
    fn admit(&self, peer: IpAddr) -> Option<Option<IpSlot>> {
        if self.proxies.iter().any(|net| net.contains(peer)) {
            return Some(None);
        }
        let ip = network_ip(peer);
        let mut per_ip = self.per_ip.lock().unwrap_or_else(PoisonError::into_inner);
        let open = per_ip.entry(ip).or_default();
        if *open >= self.max_per_ip {
            return None;
        }
        *open += 1;
        Some(Some(IpSlot {
            ip,
            per_ip: Arc::clone(&self.per_ip),
        }))
    }
}

impl Limited {
    pub(super) fn new(listener: TcpListener, cfg: &Config) -> Self {
        // Keep an idle connection alive through a legitimate long poll or
        // WebSocket heartbeat. HTTP requests have their own shorter deadline.
        let heartbeat = cfg
            .websocket
            .ping_interval_secs
            .saturating_mul(u64::from(cfg.websocket.max_missed_pongs) + 1);
        let poll = cfg
            .server
            .request_timeout_secs
            .saturating_add(crate::api::MAX_WAIT_SECS);
        Self {
            listener,
            slots: Arc::new(Semaphore::new(cfg.server.max_tcp_connections)),
            idle: Duration::from_secs(heartbeat.max(poll).saturating_add(1)),
            per_ip: Arc::new(Mutex::new(HashMap::new())),
            max_per_ip: cfg.server.max_tcp_connections_per_ip,
            // Validated with the configuration.
            proxies: cfg
                .server
                .trusted_proxies
                .iter()
                .filter_map(|p| p.parse().ok())
                .collect(),
        }
    }
}

impl Listener for Limited {
    type Addr = SocketAddr;
    type Io = Connection;

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    async fn accept(&mut self) -> (Connection, SocketAddr) {
        // Backpressure in the OS backlog, not a task per queued connection.
        let slot = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .expect("never closed");
        loop {
            let (stream, peer) = Listener::accept(&mut self.listener).await;
            let Some(ip_slot) = self.admit(peer.ip()) else {
                // This address holds all it may: close before any parsing.
                tracing::debug!(%peer, "connection refused: too many from this address");
                drop(stream);
                continue;
            };
            return (
                Connection {
                    stream,
                    _slot: slot,
                    _ip: ip_slot,
                    idle: self.idle,
                    timer: None,
                },
                peer,
            );
        }
    }
}

pub(super) struct Connection {
    pub(super) stream: TcpStream,
    _slot: OwnedSemaphorePermit,
    _ip: Option<IpSlot>,
    idle: Duration,
    timer: Option<Pin<Box<Sleep>>>,
}

impl Connection {
    fn progress<T>(
        &mut self,
        cx: &mut Context<'_>,
        result: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if result.is_ready() {
            self.timer = None;
            return result;
        }
        let timer = self.timer.get_or_insert_with(|| Box::pin(sleep(self.idle)));
        timer
            .as_mut()
            .poll(cx)
            .map(|()| Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.stream).poll_read(cx, buf);
        self.progress(cx, result)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.progress(cx, result)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::AsyncReadExt, time::timeout};

    #[tokio::test]
    async fn idle_client_releases_capacity_on_drop() {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let mut cfg = Config::default();
        cfg.server.max_tcp_connections = 1;
        let mut listener = Limited::new(tcp, &cfg);
        listener.idle = Duration::from_millis(20);
        let _first = TcpStream::connect(addr).await.unwrap();
        let (mut held, _) = listener.accept().await;
        let _second = TcpStream::connect(addr).await.unwrap();
        assert!(
            timeout(Duration::from_millis(10), listener.accept())
                .await
                .is_err()
        );
        assert_eq!(
            held.read_u8().await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        drop(held);
        timeout(Duration::from_secs(1), listener.accept())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn one_address_cannot_hold_every_socket() {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let mut cfg = Config::default();
        cfg.server.max_tcp_connections_per_ip = 2;
        let mut listener = Limited::new(tcp, &cfg);
        let mut clients = Vec::new();
        let mut held = Vec::new();
        for _ in 0..2 {
            clients.push(TcpStream::connect(addr).await.unwrap());
            held.push(listener.accept().await.0);
        }
        // The third is accepted by the OS and closed by the listener.
        let mut third = TcpStream::connect(addr).await.unwrap();
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        assert_eq!(
            third.read_u8().await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        // A freed place is reusable.
        held.pop();
        let _fourth = TcpStream::connect(addr).await.unwrap();
        timeout(Duration::from_secs(1), listener.accept())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn trusted_proxies_are_not_counted() {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let mut cfg = Config::default();
        cfg.server.max_tcp_connections_per_ip = 1;
        cfg.server.trusted_proxies = vec!["127.0.0.1".into()];
        let mut listener = Limited::new(tcp, &cfg);
        let (mut clients, mut held) = (Vec::new(), Vec::new());
        for _ in 0..3 {
            clients.push(TcpStream::connect(addr).await.unwrap());
            held.push(
                timeout(Duration::from_secs(1), listener.accept())
                    .await
                    .unwrap(),
            );
        }
    }
}

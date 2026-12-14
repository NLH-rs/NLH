//! Bound socket resources before HTTP parsing and request admission. An
//! upgraded socket retains its permit until the WebSocket is dropped.
use std::{
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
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

use crate::config::Config;

pub(super) struct Limited {
    listener: TcpListener,
    slots: Arc<Semaphore>,
    idle: Duration,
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
        let (stream, peer) = Listener::accept(&mut self.listener).await;
        (
            Connection {
                stream,
                _slot: slot,
                idle: self.idle,
                timer: None,
            },
            peer,
        )
    }
}

pub(super) struct Connection {
    pub(super) stream: TcpStream,
    _slot: OwnedSemaphorePermit,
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
}

//! ICE-TCP for the SFU (RFC 6544) with RFC 4571 framing: every packet on a
//! connection is preceded by its length as a 2-byte big-endian integer.
//!
//! One task per accepted connection reads frames and writes queued ones; the
//! SFU loop owns the connection table ([`Conns`]) and everything it needs to
//! decide: which peer a connection belongs to, when it is stale, when to drop
//! it. Every queue is bounded; a frame that does not fit is dropped, as the
//! network would.

use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
};

use super::subs::PeerId;

/// Largest frame accepted or sent (WebRTC packets are below the MTU).
pub(super) const MAX_FRAME: usize = 2048;
/// Frames queued for writing per connection.
const WRITE_QUEUE: usize = 256;
/// Events from all connection tasks to the SFU loop.
pub(super) const EVENT_QUEUE: usize = 1024;
/// Read size per syscall.
const CHUNK: usize = 4096;
/// A write that makes no progress for this long closes the connection.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// A bound connection that carries no accepted packet for this long is closed
/// (browsers send ICE consent checks every few seconds).
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Most connections from one IP address.
const MAX_PER_IP: usize = 16;

/// A frame announcing more than the allowed bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Oversize;

/// Splits a byte stream into RFC 4571 frames, buffering at most one partial
/// frame. Zero-length frames carry nothing and are skipped.
#[derive(Debug, Default)]
pub(super) struct Decoder {
    buf: Vec<u8>,
    pos: usize,
}

impl Decoder {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete frame, `None` when more bytes are needed, or an
    /// error (the stream is then unusable) for a frame above [`MAX_FRAME`].
    pub(super) fn next_frame(&mut self) -> Result<Option<Vec<u8>>, Oversize> {
        loop {
            let rest = &self.buf[self.pos..];
            let Some(&[hi, lo]) = rest.first_chunk::<2>() else {
                return Ok(None);
            };
            let len = usize::from(u16::from_be_bytes([hi, lo]));
            if len > MAX_FRAME {
                return Err(Oversize);
            }
            if len == 0 {
                self.pos += 2;
                continue;
            }
            let Some(frame) = rest.get(2..2 + len) else {
                return Ok(None);
            };
            let frame = frame.to_vec();
            self.pos += 2 + len;
            return Ok(Some(frame));
        }
    }
}

/// `payload` with its length prefix; `None` when it is empty or too large.
pub(super) fn encode(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.is_empty() || payload.len() > MAX_FRAME {
        return None;
    }
    let len = u16::try_from(payload.len()).ok()?;
    let mut frame = Vec::with_capacity(2 + payload.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    Some(frame)
}

/// What a connection task reports to the SFU loop.
#[derive(Debug)]
pub(super) enum TcpEvent {
    Frame {
        id: u64,
        source: SocketAddr,
        data: Vec<u8>,
    },
    Closed {
        id: u64,
        source: SocketAddr,
    },
}

async fn run(
    id: u64,
    source: SocketAddr,
    stream: TcpStream,
    mut queue: mpsc::Receiver<Vec<u8>>,
    events: mpsc::Sender<TcpEvent>,
) {
    let (mut reader, mut writer) = stream.into_split();
    let mut decoder = Decoder::default();
    let mut chunk = [0u8; CHUNK];
    'conn: loop {
        tokio::select! {
            read = reader.read(&mut chunk) => {
                let n = match read {
                    Ok(n) if n > 0 => n,
                    _ => break,
                };
                decoder.push(&chunk[..n]);
                loop {
                    match decoder.next_frame() {
                        Ok(Some(data)) => {
                            if events.send(TcpEvent::Frame { id, source, data }).await.is_err() {
                                return;
                            }
                        }
                        Ok(None) => break,
                        Err(Oversize) => break 'conn,
                    }
                }
            }
            frame = queue.recv() => {
                // The SFU dropped the connection.
                let Some(frame) = frame else { return };
                let write = tokio::time::timeout(WRITE_TIMEOUT, writer.write_all(&frame));
                if !matches!(write.await, Ok(Ok(()))) {
                    break;
                }
            }
        }
    }
    let _ = events.send(TcpEvent::Closed { id, source }).await;
}

struct Conn {
    id: u64,
    queue: mpsc::Sender<Vec<u8>>,
    opened: Instant,
    /// The peer whose ICE packets this connection carried, and when the last
    /// one arrived.
    bound: Option<(PeerId, Instant)>,
}

/// The SFU's table of TCP connections, keyed by remote address.
pub(super) struct Conns {
    map: HashMap<SocketAddr, Conn>,
    max: usize,
    next: u64,
    events: mpsc::Sender<TcpEvent>,
}

impl Conns {
    pub(super) fn new(max: usize, events: mpsc::Sender<TcpEvent>) -> Self {
        Self {
            map: HashMap::new(),
            max,
            next: 1,
            events,
        }
    }

    /// Starts serving an accepted connection unless the table is full.
    pub(super) fn accept(&mut self, stream: TcpStream, source: SocketAddr, now: Instant) {
        let ip = source.ip().to_canonical();
        let from_ip = |a: &SocketAddr| a.ip().to_canonical() == ip;
        if self.map.len() >= self.max
            || self.map.keys().filter(|a| from_ip(a)).count() >= MAX_PER_IP
        {
            tracing::debug!(%source, "voice: tcp connection refused (limit)");
            return;
        }
        let _ = stream.set_nodelay(true);
        let id = self.next;
        self.next += 1;
        let (queue, rx) = mpsc::channel(WRITE_QUEUE);
        self.map.insert(
            source,
            Conn {
                id,
                queue,
                opened: now,
                bound: None,
            },
        );
        tokio::spawn(run(id, source, stream, rx, self.events.clone()));
    }

    /// Whether `id` is the live connection from `source`.
    pub(super) fn is_current(&self, id: u64, source: SocketAddr) -> bool {
        self.map.get(&source).is_some_and(|c| c.id == id)
    }

    /// Forgets a connection whose task ended.
    pub(super) fn closed(&mut self, id: u64, source: SocketAddr) {
        if self.is_current(id, source) {
            self.map.remove(&source);
        }
    }

    /// Records that `peer` accepted a packet from `source`.
    pub(super) fn accepted(&mut self, source: SocketAddr, peer: PeerId, now: Instant) {
        if let Some(c) = self.map.get_mut(&source) {
            c.bound = Some((peer, now));
        }
    }

    /// Queues `payload` for the connection from `destination`, if it belongs
    /// to `peer`. A full queue drops the frame; a gone task drops the entry.
    pub(super) fn send(&mut self, peer: PeerId, destination: SocketAddr, payload: &[u8]) {
        let Some(c) = self.map.get(&destination) else {
            return;
        };
        if c.bound.map(|(p, _)| p) != Some(peer) {
            return;
        }
        let Some(frame) = encode(payload) else { return };
        if let Err(mpsc::error::TrySendError::Closed(_)) = c.queue.try_send(frame) {
            self.map.remove(&destination);
        }
    }

    /// Drops connections that never carried an accepted packet within
    /// `connect_timeout` or have been silent for [`IDLE_TIMEOUT`].
    pub(super) fn expire(&mut self, now: Instant, connect_timeout: Duration) {
        self.map.retain(|_, c| match c.bound {
            None => now.saturating_duration_since(c.opened) < connect_timeout,
            Some((_, last)) => now.saturating_duration_since(last) < IDLE_TIMEOUT,
        });
    }

    /// Drops the connections of peers that are gone.
    pub(super) fn release(&mut self, gone: &[PeerId]) {
        self.map
            .retain(|_, c| !c.bound.is_some_and(|(p, _)| gone.contains(&p)));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(payload: &[u8]) -> Vec<u8> {
        encode(payload).expect("encodable")
    }

    #[test]
    fn frames_round_trip_across_arbitrary_splits() {
        let mut wire = framed(b"hello");
        wire.extend(framed(&[7; 1500]));
        wire.extend(framed(b"!"));
        for step in [1, 2, 3, 7, 4096] {
            let mut d = Decoder::default();
            let mut got = Vec::new();
            for part in wire.chunks(step) {
                d.push(part);
                while let Some(f) = d.next_frame().expect("valid") {
                    got.push(f);
                }
            }
            assert_eq!(
                got,
                [b"hello".to_vec(), vec![7; 1500], b"!".to_vec()],
                "{step}"
            );
        }
    }

    #[test]
    fn partial_frames_wait_for_more_bytes() {
        let wire = framed(b"abcdef");
        let mut d = Decoder::default();
        d.push(&wire[..1]);
        assert_eq!(d.next_frame(), Ok(None));
        d.push(&wire[1..5]);
        assert_eq!(d.next_frame(), Ok(None));
        d.push(&wire[5..]);
        assert_eq!(d.next_frame(), Ok(Some(b"abcdef".to_vec())));
        assert_eq!(d.next_frame(), Ok(None));
    }

    #[test]
    fn oversize_frames_are_an_error() {
        let mut d = Decoder::default();
        d.push(&u16::try_from(MAX_FRAME + 1).expect("fits").to_be_bytes());
        assert_eq!(d.next_frame(), Err(Oversize));
        let mut d = Decoder::default();
        d.push(&[0xff, 0xff]);
        assert_eq!(d.next_frame(), Err(Oversize));
        // The largest allowed frame is fine.
        let mut d = Decoder::default();
        d.push(&framed(&[1; MAX_FRAME]));
        assert_eq!(
            d.next_frame().expect("valid").map(|f| f.len()),
            Some(MAX_FRAME)
        );
    }

    #[test]
    fn zero_length_frames_are_skipped() {
        let mut d = Decoder::default();
        d.push(&[0, 0, 0, 0]);
        assert_eq!(d.next_frame(), Ok(None));
        d.push(&[0, 0]);
        d.push(&framed(b"x"));
        assert_eq!(d.next_frame(), Ok(Some(b"x".to_vec())));
    }

    #[test]
    fn encode_rejects_empty_and_oversize_payloads() {
        assert_eq!(encode(&[]), None);
        assert_eq!(encode(&[0; MAX_FRAME + 1]), None);
        assert_eq!(framed(&[9, 8, 7]), [0, 3, 9, 8, 7]);
    }

    async fn pair() -> (TcpStream, TcpStream, SocketAddr) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = TcpStream::connect(addr).await.expect("connect");
        let local = client.local_addr().expect("local");
        let (server, _) = listener.accept().await.expect("accept");
        (client, server, local)
    }

    #[tokio::test]
    async fn connections_frame_both_ways_and_expire() {
        let (events, mut rx) = mpsc::channel(EVENT_QUEUE);
        let mut conns = Conns::new(4, events);
        let (mut client, server, source) = pair().await;
        let now = Instant::now();
        conns.accept(server, source, now);
        assert_eq!(conns.len(), 1);

        client.write_all(&framed(b"ping")).await.expect("write");
        let Some(TcpEvent::Frame {
            id,
            source: s,
            data,
        }) = rx.recv().await
        else {
            panic!("a frame");
        };
        assert_eq!((s, data.as_slice()), (source, &b"ping"[..]));
        assert!(conns.is_current(id, source));

        // Only the owning peer may write to it.
        conns.send(1, source, b"early");
        conns.accepted(source, 1, now);
        conns.send(2, source, b"other");
        conns.send(1, source, b"pong");
        let mut got = [0u8; 6];
        client.read_exact(&mut got).await.expect("read");
        assert_eq!(&got, &[0, 4, b'p', b'o', b'n', b'g']);

        // A malformed stream is closed and reported.
        client.write_all(&[0xff, 0xff]).await.expect("write");
        let Some(TcpEvent::Closed { id, source: s }) = rx.recv().await else {
            panic!("closed");
        };
        conns.closed(id, s);
        assert_eq!(conns.len(), 0);
    }

    #[tokio::test]
    async fn silent_connections_and_dead_peers_are_dropped_and_limits_hold() {
        let (events, _rx) = mpsc::channel(EVENT_QUEUE);
        let mut conns = Conns::new(2, events);
        let now = Instant::now();
        let mut keep = Vec::new();
        for _ in 0..3 {
            let (c, s, addr) = pair().await;
            conns.accept(s, addr, now);
            keep.push((c, addr));
        }
        assert_eq!(conns.len(), 2, "capped");
        let (a, b) = (keep[0].1, keep[1].1);
        conns.accepted(a, 7, now);
        // `b` never carried an accepted packet.
        conns.expire(now + Duration::from_secs(21), Duration::from_secs(20));
        assert_eq!(conns.len(), 1);
        conns.release(&[8]);
        assert_eq!(conns.len(), 1);
        conns.release(&[7]);
        assert_eq!(conns.len(), 0);
        let _ = b;
    }
}

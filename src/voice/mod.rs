//! Table voice and video chat: a minimal WebRTC SFU on one UDP socket (plus
//! an ICE-TCP listener on the same port for networks that block UDP).
//!
//! Each table (a cash table, or one table of a tournament) is a *room*. Only
//! players seated there may join; the server re-checks every few seconds and
//! drops whoever left. A peer's browser sends its microphone and camera once
//! and the server forwards the packets to the other peers of the room (no
//! decoding, no mixing). The codecs are restricted to Opus and VP8, so media
//! never needs transcoding between Chrome, Firefox and Safari.
//!
//! * `POST .../voice` ([`Voice::join`]) takes the browser's SDP offer and
//!   returns the answer. The server is an ICE-lite endpoint whose only
//!   candidate is `voice.public_addr`.
//! * Afterwards the server is the only offerer: it adds one send-only m-line
//!   per remote track and renegotiates over the data channel `nlh` (see
//!   [`proto`]).
//! * One tokio task ([`sfu`]) owns every `Rtc`; there are no locks around
//!   them. It multiplexes the UDP socket, the join commands and the timers.
//!
//! * With `voice.tcp` the server also advertises a passive TCP candidate on
//!   the same address ([`tcp`]: RFC 4571 framing); browsers prefer UDP and
//!   fall back to it.
//!
//! There is no TURN relay: a browser that can reach neither the UDP nor the
//! TCP port cannot take part.

mod directory;
mod proto;
mod sfu;
mod subs;
mod tcp;
mod timers;

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use tokio::{
    net::{TcpListener, UdpSocket},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    config::VoiceConfig,
    games::{Games, VoiceRoom},
};

/// Why a join failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VoiceError {
    /// The offer is not a usable SDP offer.
    #[error("{0}")]
    InvalidSdp(String),
    /// `voice.max_peers` (or the room's capacity) is reached.
    #[error("voice chat is at capacity")]
    Full,
    /// The SFU is not running.
    #[error("voice chat is unavailable")]
    Unavailable,
}

/// Largest accepted SDP offer in bytes.
pub const MAX_SDP_BYTES: usize = 64 * 1024;

/// How long a join waits for the SFU task.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Join {
    pub room: VoiceRoom,
    pub player: Uuid,
    pub sdp: String,
    pub reply: oneshot::Sender<Result<String, VoiceError>>,
}

/// The voice service: a handle for the API plus the not yet started SFU.
pub struct Voice {
    cfg: VoiceConfig,
    tx: mpsc::Sender<Join>,
    pending: Mutex<Option<mpsc::Receiver<Join>>>,
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Voice")
    }
}

impl Voice {
    /// `None` when `[voice]` is off (see [`VoiceConfig::is_on`]).
    pub fn new(cfg: &VoiceConfig) -> Option<Self> {
        if !cfg.is_on() {
            return None;
        }
        let (tx, rx) = mpsc::channel(64);
        Some(Self {
            cfg: cfg.clone(),
            tx,
            pending: Mutex::new(Some(rx)),
        })
    }

    /// Whether tables of non-play assets may use voice (`voice.real_money`).
    pub fn real_money(&self) -> bool {
        self.cfg.real_money
    }

    /// Binds the UDP socket (`socket` when given, else `voice.udp_bind`) and,
    /// with `voice.tcp`, the TCP listener (`listener` when given, else the
    /// same address), and spawns the SFU task, which ends, after telling every peer `bye`
    /// ("shutdown"), when `stop` turns true. Returns the task, or `None` when
    /// it was already started.
    pub async fn start(
        &self,
        socket: Option<UdpSocket>,
        listener: Option<TcpListener>,
        games: Arc<Games>,
        stop: watch::Receiver<bool>,
    ) -> std::io::Result<Option<JoinHandle<()>>> {
        let Some(rx) = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return Ok(None);
        };
        let public: SocketAddr = self.cfg.public_addr.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "voice.public_addr is not set",
            )
        })?;
        let socket = match socket {
            Some(s) => s,
            None => UdpSocket::bind(&self.cfg.udp_bind).await?,
        };
        let listener = if self.cfg.tcp {
            Some(match listener {
                Some(l) => l,
                None => TcpListener::bind(&self.cfg.udp_bind).await?,
            })
        } else {
            None
        };
        tracing::info!(
            bind = %socket.local_addr()?,
            public = %public,
            tcp = listener.is_some(),
            "voice chat listening (UDP{})",
            if listener.is_some() { " and TCP" } else { "" }
        );
        let seated: sfu::Seated =
            Arc::new(move |room, player| matches!(games.voice_asset(room, player), Ok(Some(_))));
        let sfu = sfu::Sfu::new(
            socket,
            listener,
            public,
            self.cfg.max_peers,
            self.cfg.max_video_kbps,
            rx,
            seated,
        );
        Ok(Some(tokio::spawn(sfu.run(stop))))
    }

    /// Joins `player` to `room` with the browser's SDP `offer`; returns the
    /// answer. The caller has checked that the player is seated.
    pub async fn join(
        &self,
        room: VoiceRoom,
        player: Uuid,
        offer: String,
    ) -> Result<String, VoiceError> {
        if offer.len() > MAX_SDP_BYTES {
            return Err(VoiceError::InvalidSdp("offer is too large".into()));
        }
        let (reply, answer) = oneshot::channel();
        let join = Join {
            room,
            player,
            sdp: offer,
            reply,
        };
        // One deadline for queueing behind a busy SFU and for its answer.
        let exchange = async {
            self.tx
                .send(join)
                .await
                .map_err(|_| VoiceError::Unavailable)?;
            answer.await.map_err(|_| VoiceError::Unavailable)?
        };
        tokio::time::timeout(REPLY_TIMEOUT, exchange)
            .await
            .unwrap_or(Err(VoiceError::Unavailable))
    }
}

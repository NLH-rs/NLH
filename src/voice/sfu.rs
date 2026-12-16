//! The SFU loop: one task owns the UDP socket, the TCP listener and every `Rtc`.
//!
//! Per wake-up the task (1) feeds the datagram, join command or timer into
//! the affected peers, (2) polls those peers until they report a timeout,
//! turning their events into [`Out`] effects (a new source, forwarded media, a
//! keyframe request, a roster change), and (3) applies the effects to the
//! other peers of the room, which are polled in turn. Peers are never removed
//! while polling; they are flagged and swept afterwards, so indices stay valid.
//!
//! The cost of a packet does not grow with the number of peers: the receiving
//! peer is found by its source address and the effects touch only the members
//! of one room (see [`Directory`]), and the next wake-up is read from ordered
//! timers (see [`Timers`]) instead of asking every peer.

use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use str0m::{
    Candidate, Event, IceConnectionState, Input, Output, Rtc,
    change::{SdpAnswer, SdpOffer, SdpPendingOffer},
    channel::{ChannelData, ChannelId},
    crypto::from_feature_flags,
    media::{Direction, KeyframeRequestKind, MediaData, MediaKind, Mid},
    net::{Protocol, Receive, TcpType},
};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::{mpsc, watch},
    time::MissedTickBehavior,
};
use uuid::Uuid;

use super::{
    Join, VoiceError,
    directory::{Directory, Entry, Origin},
    proto::{Bye, ClientMsg, MAX_MESSAGE_BYTES, PeerView, ServerMsg, TrackView},
    subs::{Change, PeerId, Subs},
    tcp::{Conns, EVENT_QUEUE, TcpEvent},
    timers::Timers,
};
use crate::{games::VoiceRoom, poker::MAX_SEATS};

/// Answers whether a player is still seated at a room's table. Blocking (it
/// takes the games lock), so it only runs on the blocking pool.
pub(super) type Seated = Arc<dyn Fn(VoiceRoom, Uuid) -> bool + Send + Sync>;

/// Datagrams at least this long are ignored (WebRTC packets are below the MTU).
const MAX_DATAGRAM: usize = 2048;
/// TCP connections allowed per peer slot (a peer may retry or hold a stale one).
const TCP_CONNS_PER_PEER: usize = 2;
/// Datagrams handled per socket wake-up before timers and commands get a turn.
const BATCH: usize = 64;
/// Most peers in one room (one per seat).
const MAX_ROOM: usize = MAX_SEATS;
/// Most media sections a client offer may contain (audio, video, channel, slack).
const MAX_OFFER_MEDIA: usize = 8;
/// Most tracks one peer may send.
const MAX_SOURCES: usize = 4;
/// How often seats are re-checked.
const CHECK_EVERY: Duration = Duration::from_secs(2);
/// A peer whose ICE has not connected within this time is dropped.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A renegotiation the client does not answer within this time drops it.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
/// Minimum spacing of keyframe requests per source track.
const KEYFRAME_EVERY: Duration = Duration::from_secs(1);
/// The data channel the browser opens.
const CHANNEL_LABEL: &str = "nlh";

/// A track a peer sends to the server.
#[derive(Debug)]
struct Source {
    mid: Mid,
    kind: MediaKind,
    last_keyframe: Option<Instant>,
    keyframe_due: bool,
}

impl Source {
    /// Whether a keyframe request may go out now; otherwise it is remembered
    /// and sent once the spacing has passed.
    fn want_keyframe(&mut self, now: Instant) -> bool {
        match self.last_keyframe {
            Some(t) if now.saturating_duration_since(t) < KEYFRAME_EVERY => {
                self.keyframe_due = true;
                false
            }
            _ => {
                self.last_keyframe = Some(now);
                self.keyframe_due = false;
                true
            }
        }
    }
}

/// Effects of one peer's events on the rest of its room.
#[derive(Debug)]
enum Out {
    /// `src` sends a new track.
    Added {
        src: usize,
        mid: Mid,
        kind: MediaKind,
    },
    /// Media of `src`, to forward: slot `slot` of [`Effects::media`] (a packet
    /// is far larger than the other effects). `video` tells video from audio.
    Media {
        src: usize,
        slot: usize,
        video: bool,
    },
    /// `src` wants the video of its room again: ask for fresh keyframes.
    VideoWanted { src: usize },
    /// A subscriber asks for a keyframe of `(src_id, mid)`.
    Keyframe { src_id: PeerId, mid: Mid },
    /// `src` changed its mic/cam state: the others' rosters change.
    RoomChanged { src: usize },
}

/// The effects of the polls since the last [`Sfu::apply`]. Both vectors keep
/// their capacity between rounds, so forwarding a packet allocates nothing here.
#[derive(Default)]
struct Effects {
    list: Vec<Out>,
    media: Vec<MediaData>,
}

impl Effects {
    fn push(&mut self, effect: Out) {
        self.list.push(effect);
    }

    fn push_media(&mut self, src: usize, data: MediaData, video: bool) {
        self.media.push(data);
        self.list.push(Out::Media {
            src,
            slot: self.media.len() - 1,
            video,
        });
    }
}

struct Peer {
    id: PeerId,
    player: Uuid,
    room: VoiceRoom,
    rtc: Rtc,
    created: Instant,
    wake: Instant,
    connected: bool,
    chan: Option<ChannelId>,
    pending: Option<(SdpPendingOffer, Instant)>,
    sources: Vec<Source>,
    subs: Subs,
    mic: bool,
    cam: bool,
    /// Whether the client wants the video of the others (`video` message).
    wants_video: bool,
    peers_dirty: bool,
    queued: bool,
    dead: bool,
    closing: bool,
    /// Source addresses that carried accepted packets, oldest first (see
    /// [`Directory`]).
    addrs: Vec<Origin>,
    /// The entry of this peer in the SFU's [`Timers`].
    timer: Option<Instant>,
}

impl Peer {
    fn new(id: PeerId, player: Uuid, room: VoiceRoom, rtc: Rtc, now: Instant) -> Self {
        Self {
            id,
            player,
            room,
            rtc,
            created: now,
            wake: now,
            connected: false,
            chan: None,
            pending: None,
            sources: Vec::new(),
            subs: Subs::default(),
            mic: false,
            cam: false,
            wants_video: true,
            peers_dirty: true,
            queued: false,
            dead: false,
            closing: false,
            addrs: Vec::new(),
            timer: None,
        }
    }

    fn kill(&mut self) {
        self.rtc.disconnect();
        self.dead = true;
    }

    /// Writes a text message on the data channel; false when it cannot be sent.
    fn send(&mut self, text: &str) -> bool {
        let Some(id) = self.chan else { return false };
        let Some(mut channel) = self.rtc.channel(id) else {
            return false;
        };
        matches!(channel.write(false, text.as_bytes()), Ok(true))
    }

    fn wants_peers(&self) -> bool {
        self.peers_dirty
            && self.chan.is_some()
            && self.pending.is_none()
            && !self.subs.needs_offer()
            && !self.closing
            && !self.dead
    }

    fn send_peers(&mut self, json: &str) {
        self.peers_dirty = false;
        if !self.send(json) {
            tracing::debug!(peer = self.id, "voice: cannot write the roster, dropping");
            self.kill();
        }
    }

    /// The next time this peer needs attention besides the `Rtc`'s own timer.
    fn deadline(&self) -> Instant {
        let mut at = if self.connected {
            None
        } else {
            Some(self.created + CONNECT_TIMEOUT)
        };
        let mut min = |t: Instant| at = Some(at.map_or(t, |a| a.min(t)));
        if let Some((_, since)) = &self.pending {
            min(*since + ANSWER_TIMEOUT);
        }
        for s in &self.sources {
            if let (true, Some(t)) = (s.keyframe_due, s.last_keyframe) {
                min(t + KEYFRAME_EVERY);
            }
        }
        at.map_or(self.wake, |a| a.min(self.wake))
    }

    fn request_keyframe(&mut self, mid: Mid, now: Instant) {
        let Some(source) = self.sources.iter_mut().find(|s| s.mid == mid) else {
            return;
        };
        if !source.want_keyframe(now) {
            return;
        }
        if let Some(mut writer) = self.rtc.writer(mid) {
            // Fails when PLI was not negotiated; nothing to do then.
            let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
        }
    }

    /// Time-driven work that is not the `Rtc`'s own.
    fn expire(&mut self, now: Instant) {
        if (!self.connected && now >= self.created + CONNECT_TIMEOUT)
            || self
                .pending
                .as_ref()
                .is_some_and(|(_, since)| now >= *since + ANSWER_TIMEOUT)
        {
            tracing::debug!(
                peer = self.id,
                "voice: handshake or renegotiation timed out"
            );
            self.kill();
            return;
        }
        for i in 0..self.sources.len() {
            let s = &self.sources[i];
            if s.keyframe_due {
                let mid = s.mid;
                self.request_keyframe(mid, now);
            }
        }
    }

    /// Offers the queued changes when no offer is pending.
    fn negotiate(&mut self, now: Instant) {
        if self.chan.is_none() || self.pending.is_some() || !self.subs.needs_offer() {
            return;
        }
        let mut api = self.rtc.sdp_api();
        let planned = self.subs.plan(|change| match change {
            Change::Add { kind, player } => Some(api.add_media(
                kind,
                Direction::SendOnly,
                Some(player.to_string()),
                None,
                None,
            )),
            Change::Stop(mid) => {
                api.stop_media(mid);
                None
            }
        });
        let applied = if planned { api.apply() } else { None };
        let Some((offer, pending)) = applied else {
            self.subs.rollback();
            return;
        };
        let json = ServerMsg::Offer {
            sdp: &offer.to_sdp_string(),
        }
        .to_json();
        if !self.send(&json) {
            self.kill();
            return;
        }
        self.pending = Some((pending, now));
    }

    /// Drives the `Rtc` until it reports its next timeout.
    fn poll(
        &mut self,
        now: Instant,
        socket: &UdpSocket,
        conns: &mut Conns,
        idx: usize,
        out: &mut Effects,
    ) {
        if self.rtc.handle_input(Input::Timeout(now)).is_err() {
            self.kill();
        }
        if !self.dead {
            self.expire(now);
        }
        loop {
            if self.dead || !self.rtc.is_alive() {
                self.dead = true;
                return;
            }
            if !self.closing {
                self.negotiate(now);
            }
            match self.rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    // A full socket buffer or queue drops the packet, as the
                    // network would.
                    match t.proto {
                        Protocol::Udp => {
                            let _ = socket.try_send_to(&t.contents, t.destination);
                        }
                        Protocol::Tcp => conns.send(self.id, t.destination, &t.contents),
                        _ => {}
                    }
                }
                Ok(Output::Timeout(t)) => {
                    self.wake = t.max(now + Duration::from_millis(1));
                    return;
                }
                Ok(Output::Event(event)) => self.on_event(event, now, idx, out),
                Err(e) => {
                    tracing::debug!(peer = self.id, error = %e, "voice: rtc failed");
                    self.kill();
                }
            }
        }
    }

    fn on_event(&mut self, event: Event, now: Instant, idx: usize, out: &mut Effects) {
        if self.closing {
            return;
        }
        match event {
            Event::Connected => self.connected = true,
            Event::IceConnectionStateChange(state) => match state {
                IceConnectionState::Connected | IceConnectionState::Completed => {
                    self.connected = true;
                }
                IceConnectionState::Disconnected => self.kill(),
                _ => {}
            },
            Event::MediaAdded(added) => {
                if added.direction.is_receiving()
                    && self.sources.len() < MAX_SOURCES
                    && !self.sources.iter().any(|s| s.mid == added.mid)
                {
                    self.sources.push(Source {
                        mid: added.mid,
                        kind: added.kind,
                        last_keyframe: None,
                        keyframe_due: false,
                    });
                    out.push(Out::Added {
                        src: idx,
                        mid: added.mid,
                        kind: added.kind,
                    });
                }
            }
            Event::MediaData(data) => {
                let Some(kind) = self
                    .sources
                    .iter()
                    .find(|s| s.mid == data.mid)
                    .map(|s| s.kind)
                else {
                    return;
                };
                if !data.contiguous && kind == MediaKind::Video {
                    self.request_keyframe(data.mid, now);
                }
                out.push_media(idx, data, kind == MediaKind::Video);
            }
            Event::KeyframeRequest(req) => {
                if let Some((src_id, mid)) = self.subs.source_of(req.mid) {
                    out.push(Out::Keyframe { src_id, mid });
                }
            }
            Event::ChannelOpen(id, label) => {
                if label == CHANNEL_LABEL && self.chan.is_none() {
                    self.chan = Some(id);
                    self.peers_dirty = true;
                }
            }
            Event::ChannelData(data) => self.on_channel_data(data, idx, out),
            Event::ChannelClose(id) if Some(id) == self.chan => self.kill(),
            _ => {}
        }
    }

    fn on_channel_data(&mut self, data: ChannelData, idx: usize, out: &mut Effects) {
        if Some(data.id) != self.chan || data.binary {
            return;
        }
        if data.data.len() > MAX_MESSAGE_BYTES {
            tracing::debug!(peer = self.id, "voice: oversized channel message, dropping");
            self.kill();
            return;
        }
        match serde_json::from_slice::<ClientMsg>(&data.data) {
            Ok(ClientMsg::Answer { sdp }) => self.on_answer(&sdp, out),
            Ok(ClientMsg::State { mic, cam }) => {
                if (self.mic, self.cam) != (mic, cam) {
                    (self.mic, self.cam) = (mic, cam);
                    out.push(Out::RoomChanged { src: idx });
                }
            }
            Ok(ClientMsg::Video { enabled }) => {
                if self.wants_video != enabled {
                    self.wants_video = enabled;
                    if enabled {
                        out.push(Out::VideoWanted { src: idx });
                    }
                }
            }
            Ok(ClientMsg::Unknown) | Err(_) => {}
        }
    }

    fn on_answer(&mut self, sdp: &str, out: &mut Effects) {
        // An answer nobody asked for is ignored.
        let Some((pending, _)) = self.pending.take() else {
            return;
        };
        let Ok(answer) = SdpAnswer::from_sdp_string(sdp) else {
            self.kill();
            return;
        };
        if self.rtc.sdp_api().accept_answer(pending, answer).is_err() {
            self.kill();
            return;
        }
        for (src_id, mid, kind) in self.subs.answered() {
            if kind == MediaKind::Video {
                out.push(Out::Keyframe { src_id, mid });
            }
        }
        self.peers_dirty = true;
    }

    /// Writes `data` of source `src` to the track carrying it, if any.
    fn forward(&mut self, src: PeerId, data: &MediaData) -> bool {
        // No simulcast: layered streams are not forwarded.
        if data.rid.is_some() {
            return false;
        }
        let Some(mid) = self.subs.out_mid(src, data.mid) else {
            return false;
        };
        let Some(writer) = self.rtc.writer(mid) else {
            return false;
        };
        let Some(pt) = writer.match_params(data.params) else {
            return false;
        };
        if let Err(e) = writer.write(pt, data.network_time, data.time, data.data.clone()) {
            tracing::debug!(peer = self.id, error = %e, "voice: forward failed");
            return false;
        }
        true
    }
}

/// The SFU state; see the module docs.
pub(super) struct Sfu {
    socket: UdpSocket,
    listener: Option<TcpListener>,
    conns: Conns,
    tcp_events: mpsc::Receiver<TcpEvent>,
    public: SocketAddr,
    max_peers: usize,
    /// `voice.max_video_kbps` (0 = no cap).
    max_video_kbps: u32,
    rx: mpsc::Receiver<Join>,
    seated: Seated,
    peers: Vec<Peer>,
    /// Lookups into `peers` by address, room and id; see [`Directory`].
    dir: Directory,
    timers: Timers,
    next_id: PeerId,
    queue: Vec<usize>,
    effects: Effects,
    /// Scratch for the peers whose timer fired.
    due: Vec<PeerId>,
    checking: bool,
}

/// Adds `b=AS:<kbps>` to the video sections of `sdp`, which browsers take as
/// the ceiling for what they send. A section that already has a bandwidth line
/// is left alone; `0` changes nothing.
fn cap_video_bitrate(sdp: &str, kbps: u32) -> String {
    if kbps == 0 {
        return sdp.to_owned();
    }
    let mut out = String::with_capacity(sdp.len() + 16);
    let (mut video, mut capped) = (false, false);
    for line in sdp.split_inclusive('\n') {
        if line.starts_with("m=") {
            (video, capped) = (line.starts_with("m=video "), false);
        } else if video && !capped {
            if line.starts_with("b=") {
                capped = true;
            } else if line.starts_with("a=") {
                // Attributes come after `i=`, `c=` and `b=` (RFC 4566).
                let eol = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
                out.push_str(&format!("b=AS:{kbps}{eol}"));
                capped = true;
            }
        }
        out.push_str(line);
    }
    out
}

/// Queues peer `i` for a poll (once).
fn enqueue(peers: &mut [Peer], queue: &mut Vec<usize>, i: usize) {
    if !peers[i].queued {
        peers[i].queued = true;
        queue.push(i);
    }
}

impl Sfu {
    pub(super) fn new(
        socket: UdpSocket,
        listener: Option<TcpListener>,
        public: SocketAddr,
        max_peers: usize,
        max_video_kbps: u32,
        rx: mpsc::Receiver<Join>,
        seated: Seated,
    ) -> Self {
        let (events, tcp_events) = mpsc::channel(EVENT_QUEUE);
        Self {
            socket,
            listener,
            conns: Conns::new(max_peers.saturating_mul(TCP_CONNS_PER_PEER), events),
            tcp_events,
            public,
            max_peers,
            max_video_kbps,
            rx,
            seated,
            peers: Vec::new(),
            dir: Directory::default(),
            timers: Timers::default(),
            next_id: 1,
            queue: Vec::new(),
            effects: Effects::default(),
            due: Vec::new(),
            checking: false,
        }
    }

    /// Runs until `stop` turns true (or its sender is gone), then says `bye`.
    pub(super) async fn run(mut self, mut stop: watch::Receiver<bool>) {
        from_feature_flags().install_process_default();
        let (check_tx, mut check_rx) = mpsc::channel::<Vec<PeerId>>(1);
        let mut ticker = tokio::time::interval(CHECK_EVERY);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut buf = vec![0u8; MAX_DATAGRAM];
        let mut frames = Vec::new();
        loop {
            let wake = self.timers.next();
            let sleeper = async {
                match wake {
                    Some(t) => tokio::time::sleep_until(t.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = stop.wait_for(|stop| *stop) => break,
                received = self.socket.recv_from(&mut buf) => {
                    let now = Instant::now();
                    if let Ok((n, source)) = received {
                        self.on_datagram(&buf[..n], source, now);
                    }
                    for _ in 1..BATCH {
                        match self.socket.try_recv_from(&mut buf) {
                            Ok((n, source)) => self.on_datagram(&buf[..n], source, now),
                            Err(_) => break,
                        }
                    }
                    self.pump(now);
                }
                accepted = async {
                    match &self.listener {
                        Some(listener) => listener.accept().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if let Ok((stream, source)) = accepted {
                        self.conns.accept(stream, source, Instant::now());
                    }
                }
                n = self.tcp_events.recv_many(&mut frames, BATCH) => {
                    if n > 0 {
                        let now = Instant::now();
                        for event in frames.drain(..) {
                            self.on_tcp(event, now);
                        }
                        self.pump(now);
                    }
                }
                command = self.rx.recv() => match command {
                    Some(join) => {
                        let result = self.join(join.room, join.player, &join.sdp, Instant::now());
                        let _ = join.reply.send(result);
                    }
                    None => break,
                },
                Some(gone) = check_rx.recv() => {
                    self.checking = false;
                    self.evict(&gone, Instant::now());
                }
                _ = ticker.tick() => {
                    self.conns.expire(Instant::now(), CONNECT_TIMEOUT);
                    self.start_check(&check_tx);
                }
                () = sleeper => {
                    let now = Instant::now();
                    self.timers.take_due(now, &mut self.due);
                    for k in 0..self.due.len() {
                        if let Some(i) = self.dir.index_of(self.due[k]) {
                            self.mark(i);
                        }
                    }
                    self.due.clear();
                    self.pump(now);
                }
            }
        }
        let now = Instant::now();
        for i in 0..self.peers.len() {
            self.retire(i, Bye::Shutdown);
        }
        self.pump(now);
        tracing::info!("voice chat stopped");
    }

    fn mark(&mut self, i: usize) {
        enqueue(&mut self.peers, &mut self.queue, i);
    }

    fn on_tcp(&mut self, event: TcpEvent, now: Instant) {
        match event {
            TcpEvent::Frame { id, source, data } => {
                if !self.conns.is_current(id, source) {
                    return;
                }
                if let Some(peer) = self.on_packet(Protocol::Tcp, &data, source, now) {
                    self.conns.accepted(source, peer, now);
                }
            }
            TcpEvent::Closed { id, source } => self.conns.closed(id, source),
        }
    }

    fn on_datagram(&mut self, data: &[u8], source: SocketAddr, now: Instant) {
        if data.len() < MAX_DATAGRAM {
            self.on_packet(Protocol::Udp, data, source, now);
        }
    }

    /// Feeds a packet to the peer that accepts it; returns that peer's id.
    fn on_packet(
        &mut self,
        proto: Protocol,
        data: &[u8],
        source: SocketAddr,
        now: Instant,
    ) -> Option<PeerId> {
        if data.is_empty() {
            return None;
        }
        // The destination is the advertised candidate, not the (possibly
        // wildcard or NATed) local socket address.
        let receive = Receive::new(proto, source, self.public, data).ok()?;
        let input = Input::Receive(now, receive);
        // The peer that took packets from this address takes the next ones;
        // only an address nobody used yet asks every peer.
        let source = Origin::new(proto, source);
        let peers = &self.peers;
        let (i, scanned) = self.dir.find(source, peers.len(), |i| {
            let p = &peers[i];
            !p.dead && !p.closing && p.rtc.is_alive() && p.rtc.accepts(&input)
        })?;
        if scanned {
            self.dir.learn(i, source, &mut self.peers[i].addrs);
        }
        if self.peers[i].rtc.handle_input(input).is_err() {
            self.peers[i].kill();
        }
        self.mark(i);
        Some(self.peers[i].id)
    }

    /// Polls every queued peer, applies their effects and sweeps the dead
    /// until nothing is left to do.
    fn pump(&mut self, now: Instant) {
        loop {
            while let Some(i) = self.queue.pop() {
                self.peers[i].queued = false;
                self.poll_peer(i, now);
                self.apply(now);
            }
            if !self.sweep() {
                break;
            }
        }
    }

    fn poll_peer(&mut self, i: usize, now: Instant) {
        if self.peers[i].wants_peers() {
            let json = ServerMsg::Peers {
                peers: &self.views_for(i),
            }
            .to_json();
            self.peers[i].send_peers(&json);
        }
        self.peers[i].poll(now, &self.socket, &mut self.conns, i, &mut self.effects);
        // Events of this poll (an answer, a state change) may have made the
        // roster stale again.
        if self.peers[i].wants_peers() {
            self.mark(i);
        }
        // Everything that moves the deadline happens while polling.
        let peer = &mut self.peers[i];
        let at = peer.deadline();
        self.timers.set(peer.id, peer.timer, at);
        peer.timer = Some(at);
    }

    /// The other peers of `i`'s room with the tracks `i` receives from them.
    fn views_for(&self, i: usize) -> Vec<PeerView> {
        let me = &self.peers[i];
        self.dir
            .members(me.room)
            .iter()
            .filter(|&&j| j != i)
            .map(|&j| &self.peers[j])
            .filter(|p| !p.closing && !p.dead)
            .map(|p| PeerView {
                player: p.player,
                mic: p.mic,
                cam: p.cam,
                tracks: me
                    .subs
                    .tracks_of(p.id)
                    .map(|(mid, kind)| TrackView {
                        mid: mid.to_string(),
                        kind: if kind == MediaKind::Audio {
                            "audio"
                        } else {
                            "video"
                        },
                    })
                    .collect(),
            })
            .collect()
    }

    /// Applies the effects the last poll produced to the rest of the room.
    fn apply(&mut self, now: Instant) {
        let mut fx = std::mem::take(&mut self.effects);
        let Self {
            peers, queue, dir, ..
        } = self;
        for effect in fx.list.drain(..) {
            match effect {
                Out::Added { src, mid, kind } => {
                    let (id, player, room) = {
                        let p = &peers[src];
                        (p.id, p.player, p.room)
                    };
                    for &j in dir.members(room) {
                        if j != src && !peers[j].closing {
                            peers[j].subs.add(id, player, mid, kind);
                            enqueue(peers, queue, j);
                        }
                    }
                }
                Out::Media { src, slot, video } => {
                    let data = &fx.media[slot];
                    let (id, room) = (peers[src].id, peers[src].room);
                    for &j in dir.members(room) {
                        // Video nobody looks at costs the most to send.
                        if j != src
                            && (!video || peers[j].wants_video)
                            && peers[j].forward(id, data)
                        {
                            enqueue(peers, queue, j);
                        }
                    }
                }
                Out::Keyframe { src_id, mid } => {
                    if let Some(j) = dir.index_of(src_id) {
                        peers[j].request_keyframe(mid, now);
                        enqueue(peers, queue, j);
                    }
                }
                Out::VideoWanted { src } => {
                    let wanted: Vec<(PeerId, Mid)> =
                        peers[src].subs.open_sources(MediaKind::Video).collect();
                    for (src_id, mid) in wanted {
                        if let Some(j) = dir.index_of(src_id) {
                            peers[j].request_keyframe(mid, now);
                            enqueue(peers, queue, j);
                        }
                    }
                }
                Out::RoomChanged { src } => {
                    for &j in dir.members(peers[src].room) {
                        if j != src {
                            peers[j].peers_dirty = true;
                            enqueue(peers, queue, j);
                        }
                    }
                }
            }
        }
        fx.media.clear();
        self.effects = fx;
    }

    /// Removes dead and closed peers and tells their rooms. Returns whether
    /// any was removed.
    fn sweep(&mut self) -> bool {
        let mut gone = Vec::new();
        let mut rooms: Vec<VoiceRoom> = Vec::new();
        let timers = &mut self.timers;
        self.peers.retain(|p| {
            let leave = p.dead || p.closing;
            if leave {
                gone.push(p.id);
                timers.clear(p.id, p.timer);
                if !rooms.contains(&p.room) {
                    rooms.push(p.room);
                }
            }
            !leave
        });
        if gone.is_empty() {
            return false;
        }
        self.conns.release(&gone);
        // Indices shifted.
        self.dir.rebuild(self.peers.iter().map(|p| Entry {
            id: p.id,
            room: p.room,
            sources: &p.addrs,
        }));
        for room in rooms {
            for &j in self.dir.members(room) {
                for id in &gone {
                    self.peers[j].subs.remove_source(*id);
                }
                self.peers[j].peers_dirty = true;
                enqueue(&mut self.peers, &mut self.queue, j);
            }
        }
        true
    }

    /// Ends peer `i`'s session with a `bye`; the next [`Self::pump`] flushes
    /// and removes it.
    fn retire(&mut self, i: usize, reason: Bye) {
        let peer = &mut self.peers[i];
        if peer.closing || peer.dead {
            return;
        }
        let json = ServerMsg::Bye { reason }.to_json();
        if peer.send(&json) {
            peer.closing = true;
        } else {
            // Nobody to tell: no channel yet.
            peer.dead = true;
        }
        self.mark(i);
    }

    /// Handles a join: validates, answers the offer, replaces an older peer of
    /// the same player and introduces the newcomer to the room.
    fn join(
        &mut self,
        room: VoiceRoom,
        player: Uuid,
        sdp: &str,
        now: Instant,
    ) -> Result<String, VoiceError> {
        let live = |p: &&Peer| !p.closing && !p.dead;
        let members = self.dir.members(room);
        let existing = members
            .iter()
            .copied()
            .find(|&i| self.peers[i].player == player && live(&&self.peers[i]));
        let replaced = usize::from(existing.is_some());
        let in_room = members.iter().filter(|&&i| live(&&self.peers[i])).count();
        if self.peers.iter().filter(live).count() - replaced >= self.max_peers
            || in_room - replaced >= MAX_ROOM
        {
            return Err(VoiceError::Full);
        }
        let (rtc, answer) = self.accept(sdp, now)?;
        if let Some(i) = existing {
            self.retire(i, Bye::Replaced);
            self.pump(now);
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut peer = Peer::new(id, player, room, rtc, now);
        for other in self
            .dir
            .members(room)
            .iter()
            .map(|&j| &self.peers[j])
            .filter(|p| !p.closing)
        {
            for s in &other.sources {
                peer.subs.add(other.id, other.player, s.mid, s.kind);
            }
        }
        self.dir.admit(self.peers.len(), id, room);
        self.peers.push(peer);
        for k in 0..self.dir.members(room).len() {
            let j = self.dir.members(room)[k];
            self.peers[j].peers_dirty = true;
            self.mark(j);
        }
        self.pump(now);
        Ok(answer)
    }

    /// Builds the server side of a connection and answers `sdp`.
    fn accept(&self, sdp: &str, now: Instant) -> Result<(Rtc, String), VoiceError> {
        let invalid =
            |e: &dyn std::fmt::Display| VoiceError::InvalidSdp(format!("invalid offer: {e}"));
        let sections = sdp.lines().filter(|l| l.starts_with("m=")).count();
        if sections == 0 || sections > MAX_OFFER_MEDIA {
            return Err(VoiceError::InvalidSdp(format!(
                "the offer must have 1 to {MAX_OFFER_MEDIA} media sections"
            )));
        }
        let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| invalid(&e))?;
        // Opus and VP8 only: forwarding then never needs transcoding.
        let mut rtc = Rtc::builder()
            .set_ice_lite(true)
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(true)
            .set_sctp_max_message_size(MAX_MESSAGE_BYTES as u32)
            .build(now);
        let candidate = Candidate::host(self.public, "udp").map_err(|e| {
            tracing::error!(error = %e, public = %self.public, "voice: unusable public_addr");
            VoiceError::Unavailable
        })?;
        rtc.add_local_candidate(candidate);
        if self.listener.is_some() {
            // The same address over TCP; browsers connect actively. Host TCP
            // candidates rank below host UDP ones, so UDP wins when it works.
            let candidate = Candidate::builder()
                .tcp()
                .host(self.public)
                .tcptype(TcpType::Passive)
                .build()
                .map_err(|e| {
                    tracing::error!(error = %e, public = %self.public, "voice: unusable public_addr");
                    VoiceError::Unavailable
                })?;
            rtc.add_local_candidate(candidate);
        }
        let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| invalid(&e))?;
        Ok((
            rtc,
            cap_video_bitrate(&answer.to_sdp_string(), self.max_video_kbps),
        ))
    }

    /// Starts a seat check on the blocking pool (one at a time).
    fn start_check(&mut self, tx: &mpsc::Sender<Vec<PeerId>>) {
        if self.checking || self.peers.is_empty() {
            return;
        }
        self.checking = true;
        let members: Vec<_> = self
            .peers
            .iter()
            .filter(|p| !p.closing && !p.dead)
            .map(|p| (p.id, p.room, p.player))
            .collect();
        let seated = Arc::clone(&self.seated);
        let tx = tx.clone();
        tokio::task::spawn_blocking(move || {
            let gone = members
                .into_iter()
                .filter(|&(_, room, player)| !seated(room, player))
                .map(|(id, ..)| id)
                .collect();
            let _ = tx.blocking_send(gone);
        });
    }

    /// Ends the sessions of peers that are no longer seated.
    fn evict(&mut self, gone: &[PeerId], now: Instant) {
        for id in gone {
            if let Some(i) = self.dir.index_of(*id) {
                self.retire(i, Bye::NotSeated);
            }
        }
        self.pump(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SDP: &str = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=mid:0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\nc=IN IP4 0.0.0.0\r\na=mid:1\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nc=IN IP4 0.0.0.0\r\na=mid:2\r\n";

    #[test]
    fn the_video_section_gets_a_bandwidth_cap_and_nothing_else_changes() {
        let capped = cap_video_bitrate(SDP, 400);
        assert_eq!(capped.matches("b=AS:400\r\n").count(), 1);
        assert!(capped.contains("c=IN IP4 0.0.0.0\r\nb=AS:400\r\na=mid:1\r\n"));
        assert_eq!(capped.replace("b=AS:400\r\n", ""), SDP);
        assert_eq!(cap_video_bitrate(SDP, 0), SDP);
        // Applying it twice, or to a section with a limit, adds nothing.
        assert_eq!(cap_video_bitrate(&capped, 400), capped);
    }
}

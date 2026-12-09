//! Table voice chat: signalling over HTTP and media through the real SFU on
//! loopback, with two in-process str0m clients standing in for browsers
//! (send-only audio and video plus the data channel "nlh", as web/js/rtc/voice.js).

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use nlh::{api::AppState, games::Games};
use serde_json::{Value, json};
use std::net::SocketAddr;
use str0m::{
    Candidate, Event, Input, Output, Rtc,
    change::{SdpAnswer, SdpOffer, SdpPendingOffer},
    channel::ChannelId,
    crypto::from_feature_flags,
    media::{Direction, Frequency, MediaKind, MediaTime, Mid},
    net::{Protocol, Receive, TcpType},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream, UdpSocket},
    sync::watch,
};

use super::{
    agents::agent_key,
    common::{App, Player, play_config, secrets},
};

/// A loopback UDP socket and a TCP listener on the same port.
async fn sockets() -> (UdpSocket, TcpListener) {
    for _ in 0..20 {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("tcp");
        let addr = listener.local_addr().expect("addr");
        if let Ok(socket) = UdpSocket::bind(addr).await {
            return (socket, listener);
        }
    }
    panic!("no port free for both UDP and TCP");
}

/// An app with `[voice]` on and its SFU running on loopback (UDP and TCP on
/// one port, whose address is returned).
async fn voice_app(real_money: bool) -> (App, watch::Sender<bool>, SocketAddr) {
    from_feature_flags().install_process_default();
    let (socket, listener) = sockets().await;
    let addr = socket.local_addr().expect("addr");
    let extra = format!(
        "[voice]\nenabled = true\nudp_bind = \"{addr}\"\npublic_addr = \"{addr}\"\nreal_money = {real_money}\n"
    );
    let app = App::new(&play_config(&extra), &secrets(false));
    let (stop, stopped) = watch::channel(false);
    let games: Arc<Games> = Arc::clone(app.state.games());
    let voice = AppState::voice(&app.state).expect("voice on");
    voice
        .start(Some(socket), Some(listener), games, stopped)
        .await
        .expect("sfu starts")
        .expect("first start");
    (app, stop, addr)
}

async fn seat(app: &App, p: &Player) -> String {
    let (s, v) = app
        .post(
            "/v1/tables/seat",
            &p.token,
            json!({"game": "play-1-2", "buy_in": 100}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["id"].as_str().expect("table id").to_owned()
}

/// How a stand-in reaches the server.
enum Transport {
    Udp(UdpSocket),
    /// An active ICE-TCP connection; RFC 4571 frames, `inbox` holds the
    /// bytes not yet forming a whole frame.
    Tcp {
        stream: TcpStream,
        local: SocketAddr,
        inbox: Vec<u8>,
    },
}

/// A browser stand-in: one `Rtc` on its own socket.
struct Client {
    rtc: Rtc,
    transport: Transport,
    pending: Option<SdpPendingOffer>,
    chan: Option<ChannelId>,
    audio: Option<Mid>,
    connected: bool,
    peers: Value,
    bye: Option<String>,
    received: HashMap<Mid, usize>,
    sent: u64,
    buf: Vec<u8>,
}

impl Client {
    async fn new() -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").await.expect("udp");
        let mut rtc = Rtc::builder().build(Instant::now());
        let local = socket.local_addr().expect("addr");
        rtc.add_local_candidate(Candidate::host(local, "udp").expect("candidate"));
        Self::with(rtc, Transport::Udp(socket))
    }

    /// A client behind a firewall that only lets TCP through to `server`.
    async fn tcp_only(server: SocketAddr) -> Self {
        let socket = TcpSocket::new_v4().expect("socket");
        socket
            .bind("127.0.0.1:0".parse().expect("addr"))
            .expect("bind");
        let local = socket.local_addr().expect("addr");
        let stream = socket.connect(server).await.expect("connect");
        let mut rtc = Rtc::builder().build(Instant::now());
        let candidate = Candidate::builder()
            .tcp()
            .host(local)
            .tcptype(TcpType::Active)
            .build()
            .expect("candidate");
        rtc.add_local_candidate(candidate);
        Self::with(
            rtc,
            Transport::Tcp {
                stream,
                local,
                inbox: Vec::new(),
            },
        )
    }

    fn with(rtc: Rtc, transport: Transport) -> Self {
        Self {
            rtc,
            transport,
            pending: None,
            chan: None,
            audio: None,
            connected: false,
            peers: Value::Null,
            bye: None,
            received: HashMap::new(),
            sent: 0,
            buf: vec![0; 2000],
        }
    }

    /// The offer a browser makes: send-only audio and video and the data channel.
    fn offer(&mut self) -> String {
        let mut api = self.rtc.sdp_api();
        let audio = api.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
        api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        api.add_channel("nlh".into());
        let (offer, pending) = api.apply().expect("an offer");
        self.audio = Some(audio);
        self.pending = Some(pending);
        offer.to_sdp_string()
    }

    fn answered(&mut self, sdp: &str) {
        let answer = SdpAnswer::from_sdp_string(sdp).expect("answer parses");
        let pending = self.pending.take().expect("pending offer");
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .expect("answer accepted");
    }

    fn send(&mut self, message: &Value) {
        let id = self.chan.expect("channel open");
        let mut channel = self.rtc.channel(id).expect("channel");
        channel
            .write(false, message.to_string().as_bytes())
            .expect("write");
    }

    fn on_message(&mut self, data: &[u8]) {
        let message: Value = serde_json::from_slice(data).expect("json");
        match message["type"].as_str() {
            Some("offer") => {
                let offer = SdpOffer::from_sdp_string(message["sdp"].as_str().expect("sdp"))
                    .expect("offer");
                let answer = self.rtc.sdp_api().accept_offer(offer).expect("accept");
                self.send(&json!({"type": "answer", "sdp": answer.to_sdp_string()}));
            }
            Some("peers") => self.peers = message["peers"].clone(),
            Some("bye") => self.bye = message["reason"].as_str().map(str::to_owned),
            other => panic!("unexpected message {other:?}"),
        }
    }

    /// Drains the `Rtc`, then waits a little for one datagram (or TCP bytes).
    async fn step(&mut self) {
        loop {
            match self.rtc.poll_output().expect("poll") {
                Output::Transmit(t) => match &mut self.transport {
                    Transport::Udp(socket) => {
                        let _ = socket.send_to(&t.contents, t.destination).await;
                    }
                    Transport::Tcp { stream, .. } => {
                        let len = u16::try_from(t.contents.len()).expect("small packet");
                        let mut frame = len.to_be_bytes().to_vec();
                        frame.extend_from_slice(&t.contents);
                        stream.write_all(&frame).await.expect("tcp write");
                    }
                },
                Output::Timeout(_) => break,
                Output::Event(event) => match event {
                    Event::Connected => self.connected = true,
                    Event::ChannelOpen(id, _) => {
                        self.chan = Some(id);
                        self.send(&json!({"type": "state", "mic": true, "cam": false}));
                    }
                    Event::ChannelData(d) => self.on_message(&d.data),
                    Event::MediaData(d) => *self.received.entry(d.mid).or_default() += 1,
                    _ => {}
                },
            }
        }
        let now = Instant::now();
        let mut packets: Vec<(Protocol, SocketAddr, SocketAddr, Vec<u8>)> = Vec::new();
        match &mut self.transport {
            Transport::Udp(socket) => {
                let wait =
                    tokio::time::timeout(Duration::from_millis(3), socket.recv_from(&mut self.buf));
                if let Ok(Ok((n, source))) = wait.await {
                    let destination = socket.local_addr().expect("addr");
                    packets.push((Protocol::Udp, source, destination, self.buf[..n].to_vec()));
                }
            }
            Transport::Tcp {
                stream,
                local,
                inbox,
            } => {
                let wait =
                    tokio::time::timeout(Duration::from_millis(3), stream.read(&mut self.buf));
                if let Ok(Ok(n)) = wait.await {
                    assert!(n > 0, "the server closed the TCP connection");
                    inbox.extend_from_slice(&self.buf[..n]);
                }
                let source = stream.peer_addr().expect("peer");
                while inbox.len() >= 2 {
                    let len = usize::from(u16::from_be_bytes([inbox[0], inbox[1]]));
                    if inbox.len() < 2 + len {
                        break;
                    }
                    let frame: Vec<u8> = inbox.drain(..2 + len).skip(2).collect();
                    packets.push((Protocol::Tcp, source, *local, frame));
                }
            }
        }
        if packets.is_empty() {
            self.rtc.handle_input(Input::Timeout(now)).expect("timeout");
        }
        for (proto, source, destination, data) in packets {
            let receive = Receive::new(proto, source, destination, &data).expect("packet");
            self.rtc
                .handle_input(Input::Receive(now, receive))
                .expect("input");
        }
    }

    /// One 20 ms Opus frame of silence on the microphone's m-line.
    fn speak(&mut self) {
        let (Some(mid), true) = (self.audio, self.connected) else {
            return;
        };
        let Some(writer) = self.rtc.writer(mid) else {
            return;
        };
        let Some(pt) = writer.payload_params().next().map(|p| p.pt()) else {
            return;
        };
        let time = MediaTime::new(self.sent * 960, Frequency::FORTY_EIGHT_KHZ);
        if writer
            .write(pt, Instant::now(), time, vec![0xf8, 0xff, 0xfe])
            .is_ok()
        {
            self.sent += 1;
        }
    }

    /// The m-line on which this client receives `player`'s `kind`, per `peers`.
    fn mid_of(&self, player: &str, kind: &str) -> Option<Mid> {
        let peer = self
            .peers
            .as_array()?
            .iter()
            .find(|p| p["player"] == player)?;
        let track = peer["tracks"]
            .as_array()?
            .iter()
            .find(|t| t["kind"] == kind)?;
        Some(Mid::from(track["mid"].as_str()?))
    }
}

/// Steps both clients (A speaking) until `done` holds, at most 10 s.
async fn run_until(a: &mut Client, b: &mut Client, mut done: impl FnMut(&Client, &Client) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    let mut next_frame = Instant::now();
    while !done(a, b) {
        assert!(
            Instant::now() < end,
            "timed out; a peers {}, b peers {}",
            a.peers,
            b.peers
        );
        if Instant::now() >= next_frame {
            a.speak();
            next_frame += Duration::from_millis(20);
        }
        a.step().await;
        b.step().await;
    }
}

async fn join(app: &App, path: &str, token: &str, sdp: String) -> (StatusCode, Value) {
    app.post(path, token, json!({"sdp": sdp})).await
}

#[tokio::test]
async fn two_players_hear_each_other_through_the_sfu() {
    let (app, stop, _) = voice_app(false).await;
    app.tick(0);
    let (alice, bob, carol) = (
        app.signup("alice").await,
        app.signup("bob").await,
        app.signup("carol").await,
    );
    let table = seat(&app, &alice).await;
    assert_eq!(seat(&app, &bob).await, table);
    let path = format!("/v1/tables/{table}/voice");

    let (mut a, mut b) = (Client::new().await, Client::new().await);
    let (s, v) = join(&app, &path, &alice.token, a.offer()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    a.answered(v["sdp"].as_str().expect("sdp"));
    let (s, v) = join(&app, &path, &bob.token, b.offer()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    b.answered(v["sdp"].as_str().expect("sdp"));

    // Bob learns which m-line carries Alice's microphone and receives her packets on it.
    let alice_id = alice.id.to_string();
    run_until(&mut a, &mut b, |_, b| {
        b.mid_of(&alice_id, "audio")
            .is_some_and(|mid| b.received.get(&mid).copied().unwrap_or(0) >= 5)
    })
    .await;
    let peer = b
        .peers
        .as_array()
        .expect("peers")
        .iter()
        .find(|p| p["player"] == alice_id.as_str())
        .expect("alice");
    assert_eq!((&peer["mic"], &peer["cam"]), (&json!(true), &json!(false)));
    assert!(b.mid_of(&alice_id, "video").is_some(), "{}", b.peers);
    // Alice sees Bob in her roster too, but nothing of her own.
    let bob_id = bob.id.to_string();
    run_until(&mut a, &mut b, |a, _| a.mid_of(&bob_id, "audio").is_some()).await;
    assert!(
        a.peers
            .as_array()
            .expect("peers")
            .iter()
            .all(|p| p["player"] != alice_id.as_str())
    );

    // Voice is for the people at the table: an agent key of a seated player cannot listen in.
    let (_, key) = agent_key(&app, &bob, "bot").await;
    let (s, v) = join(&app, &path, &key, Client::new().await.offer()).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("agent_key_forbidden"))
    );
    // Only seated players may join; bad offers are client errors.
    let mut c = Client::new().await;
    let (s, v) = join(&app, &path, &carol.token, c.offer()).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_seated"))
    );
    let (s, v) = join(&app, &path, &bob.token, "v=0\r\nnonsense".into()).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_sdp")),
        "{v}"
    );
    let (s, v) = join(
        &app,
        &format!("/v1/tables/{}/voice", uuid::Uuid::new_v4()),
        &bob.token,
        c.offer(),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");

    // Leaving the table ends the voice chat there: bye, and Bob's roster empties.
    let (s, v) = app
        .post_empty(&format!("/v1/tables/{table}/leave"), &alice.token)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    run_until(&mut a, &mut b, |a, b| {
        a.bye.as_deref() == Some("not_seated") && b.peers.as_array().is_some_and(Vec::is_empty)
    })
    .await;
    stop.send(true).expect("stop");
}

/// Behind a firewall that blocks UDP the stand-ins only have an active TCP
/// candidate: ICE, DTLS, the data channel and the media all ride RFC 4571
/// frames over the SFU's TCP listener.
#[tokio::test]
async fn players_hear_each_other_over_tcp_only() {
    let (app, stop, server) = voice_app(false).await;
    app.tick(0);
    let (alice, bob) = (app.signup("alice").await, app.signup("bob").await);
    let table = seat(&app, &alice).await;
    assert_eq!(seat(&app, &bob).await, table);
    let path = format!("/v1/tables/{table}/voice");

    let (mut a, mut b) = (
        Client::tcp_only(server).await,
        Client::tcp_only(server).await,
    );
    let offer = a.offer();
    let (s, v) = join(&app, &path, &alice.token, offer).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let answer = v["sdp"].as_str().expect("sdp");
    assert!(
        answer.contains("tcptype passive"),
        "the answer offers a passive TCP candidate: {answer}"
    );
    a.answered(answer);
    let offer = b.offer();
    let (s, v) = join(&app, &path, &bob.token, offer).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    b.answered(v["sdp"].as_str().expect("sdp"));

    let alice_id = alice.id.to_string();
    run_until(&mut a, &mut b, |_, b| {
        b.mid_of(&alice_id, "audio")
            .is_some_and(|mid| b.received.get(&mid).copied().unwrap_or(0) >= 5)
    })
    .await;
    stop.send(true).expect("stop");
}

#[tokio::test]
async fn voice_is_announced_and_off_by_default() {
    let app = App::play("");
    let (s, room) = app.get("/v1/room", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        room["voice"],
        json!({"enabled": false, "real_money": false})
    );
    let alice = app.signup("alice").await;
    app.tick(0);
    let table = seat(&app, &alice).await;
    let (s, _) = app
        .post(
            &format!("/v1/tables/{table}/voice"),
            &alice.token,
            json!({"sdp": "v=0"}),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (app, stop, _) = voice_app(true).await;
    let (_, room) = app.get("/v1/room", None).await;
    assert_eq!(room["voice"], json!({"enabled": true, "real_money": true}));
    stop.send(true).expect("stop");
}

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
use str0m::{
    Candidate, Event, Input, Output, Rtc,
    change::{SdpAnswer, SdpOffer, SdpPendingOffer},
    channel::ChannelId,
    crypto::from_feature_flags,
    media::{Direction, Frequency, MediaKind, MediaTime, Mid},
    net::{Protocol, Receive},
};
use tokio::{net::UdpSocket, sync::watch};

use super::{
    agents::agent_key,
    common::{App, Player, play_config, secrets},
};

/// An app with `[voice]` on and its SFU running on a loopback socket.
async fn voice_app(real_money: bool) -> (App, watch::Sender<bool>) {
    from_feature_flags().install_process_default();
    let socket = UdpSocket::bind("127.0.0.1:0").await.expect("udp");
    let addr = socket.local_addr().expect("addr");
    let extra = format!(
        "[voice]\nenabled = true\nudp_bind = \"{addr}\"\npublic_addr = \"{addr}\"\nreal_money = {real_money}\n"
    );
    let app = App::new(&play_config(&extra), &secrets(false));
    let (stop, stopped) = watch::channel(false);
    let games: Arc<Games> = Arc::clone(app.state.games());
    let voice = AppState::voice(&app.state).expect("voice on");
    voice
        .start(Some(socket), games, stopped)
        .await
        .expect("sfu starts")
        .expect("first start");
    (app, stop)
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

/// A browser stand-in: one `Rtc` on its own UDP socket.
struct Client {
    rtc: Rtc,
    socket: UdpSocket,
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
        Self {
            rtc,
            socket,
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

    /// Drains the `Rtc`, then waits a little for one datagram.
    async fn step(&mut self) {
        loop {
            match self.rtc.poll_output().expect("poll") {
                Output::Transmit(t) => {
                    let _ = self.socket.send_to(&t.contents, t.destination).await;
                }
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
        let wait = tokio::time::timeout(
            Duration::from_millis(3),
            self.socket.recv_from(&mut self.buf),
        );
        let now = Instant::now();
        match wait.await {
            Ok(Ok((n, source))) => {
                let destination = self.socket.local_addr().expect("addr");
                let receive = Receive::new(Protocol::Udp, source, destination, &self.buf[..n])
                    .expect("datagram");
                self.rtc
                    .handle_input(Input::Receive(now, receive))
                    .expect("input");
            }
            _ => self.rtc.handle_input(Input::Timeout(now)).expect("timeout"),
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
    let (app, stop) = voice_app(false).await;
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

    let (app, stop) = voice_app(true).await;
    let (_, room) = app.get("/v1/room", None).await;
    assert_eq!(room["voice"], json!({"enabled": true, "real_money": true}));
    stop.send(true).expect("stop");
}

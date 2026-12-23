//! Run with FFmpeg and ffprobe on PATH:
//! `cargo test --test hand_video_cli -- --ignored`.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    thread,
};

use resvg::tiny_skia::{Color, Pixmap};
use serde_json::{Value, json};

const HAND: &str = "0573547a-45b3-4092-bda0-3639ad1faebc";
const ALICE: &str = "53b98ea9-9064-4a55-8623-e9525661d19f";
const BOB: &str = "359ed5a4-ffe6-449c-85aa-7635bf5a8f89";

fn write_presentation(dir: &Path) -> std::path::PathBuf {
    let sidecar_dir = dir.join("branding");
    fs::create_dir(&sidecar_dir).unwrap();
    let mut avatar = Pixmap::new(120, 120).unwrap();
    avatar.fill(Color::from_rgba8(255, 0, 255, 255));
    avatar.save_png(sidecar_dir.join("alice.png")).unwrap();
    let sidecar = sidecar_dir.join("players.json");
    fs::write(
        &sidecar,
        json!({"version":1,"hand_id":HAND,"players":[
            {"seat":0,"display_name":"  Model <A>  ","avatar":"alice.png"},
            {"seat":1,"display_name":"Model B"}
        ]})
        .to_string(),
    )
    .unwrap();
    sidecar
}

fn fixture() -> Value {
    let action = |kind, player, seat, amount, pot| {
        json!({
            "street":"preflop","seat":seat,"player":player,"type":kind,
            "amount":amount,"to":amount,"pot":pot,"at":1700000000000_u64
        })
    };
    json!({
        "id":HAND,"hand_number":1,"asset":"play","small_blind":1,"big_blind":2,"ante":0,
        "started_at":1700000000000_u64,"ended_at":1700000000300_u64,
        "players":[{"player":ALICE,"name":"Alice","seat":0},{"player":BOB,"name":"Bob","seat":1}],
        "board":[],"pot":2,"winners":[{"player":BOB,"name":"Bob","amount":2}],
        "button":0,"seats":[
            {"seat":0,"player":ALICE,"name":"Alice","stack":200,"cards":null,"shown":false},
            {"seat":1,"player":BOB,"name":"Bob","stack":200,"cards":null,"shown":false}
        ],
        "actions":[
            action("small_blind",ALICE,0,1,1),action("big_blind",BOB,1,2,3),
            action("fold",ALICE,0,0,3)
        ],
        "streets":{},"pots":[{"amount":2,"winners":[{"seat":1,"player":BOB,"amount":2}]}],
        "rake":0,"reveal":"partial"
    })
}

fn probe(path: &Path) -> Value {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-of", "json"])
        .arg(path)
        .output()
        .expect("ffprobe on PATH");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn renders_branded_svg_and_png_without_commentary_or_ffmpeg() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("hand.json");
    let mut hand = fixture();
    hand["room"] = json!({"name":"River Club", "website":"river.example"});
    hand["seats"][0]["agent_alias"] = json!("Published Model");
    hand["presentation"] = json!({"version":1,"hand_id":HAND,"players":[
        {"seat":0,"avatar":"must-not-be-read.png"}
    ]});
    fs::write(&input, hand.to_string()).unwrap();
    let sidecar = write_presentation(tmp.path());
    let svg = tmp.path().join("deal.svg");
    let png = tmp.path().join("deal.png");
    let final_svg = tmp.path().join("final.svg");
    let render = |output: &Path, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_nlh"))
            .env_remove("PATH")
            .arg("hand")
            .arg(&input)
            .arg("-o")
            .arg(output)
            .arg("--presentation")
            .arg(&sidecar)
            .args(extra)
            .output()
            .unwrap()
    };
    for (output, extra) in [
        (&svg, ["--step", "0"].as_slice()),
        (&png, ["--step", "0", "--layout", "portrait"].as_slice()),
        (&final_svg, [].as_slice()),
    ] {
        let result = render(output, extra);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let deal = fs::read_to_string(&svg).unwrap();
    assert!(deal.contains("Model &lt;A&gt;"));
    assert!(deal.contains("Model B"));
    assert!(deal.contains("data:image/png;base64,"));
    assert!(deal.contains(">RIVER.EXAMPLE</text>"));
    assert!(!deal.contains("Published Model"), "editorial override wins");
    assert!(!deal.contains("alice.png") && !deal.contains("Alice"));
    assert_ne!(deal, fs::read_to_string(&final_svg).unwrap());
    let pixels = Pixmap::load_png(png).unwrap();
    assert_eq!((pixels.width(), pixels.height()), (720, 1280));
    assert!(
        pixels
            .pixels()
            .iter()
            .any(|p| p.red() > 245 && p.green() < 10 && p.blue() > 245)
    );

    assert!(!render(&svg, &[]).status.success());
    assert_eq!(fs::read_to_string(&svg).unwrap(), deal);
    let result = render(&svg, &["--force", "--step", "99"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("--step must be between 0 and"));
    let result = render(&svg, &["--force"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read_to_string(&svg).unwrap(),
        fs::read_to_string(&final_svg).unwrap()
    );
}

/// A server that answers GET requests from `files` until the test ends.
fn serve(files: Vec<(&'static str, &'static str, String)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let request = lines.next().unwrap().unwrap();
            while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
            let path = request.split(' ').nth(1).unwrap();
            let (status, media, body) = files
                .iter()
                .find(|(name, _, _)| *name == path)
                .map_or(("404 Not Found", "text/plain", ""), |(_, media, body)| {
                    ("200 OK", media, body)
                });
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {media}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    origin
}

#[test]
fn a_linked_hand_wears_the_look_of_its_room_and_the_view_of_the_link() {
    let room = json!({
        "name":"River Club","website":"river.example","logo":"/v1/room/assets/logo.svg",
        "layout":{"table":"octagon","cards":"classic"},
        "art":{"card_back":"/v1/room/assets/gone.png","from_a_newer_server":1},
        "theme":{"dark":{"felt_hi":"#123456"},"felt":"room"},
        "voice":{"enabled":true}
    });
    let origin = serve(vec![
        (
            concat!("/hand/", "0573547a-45b3-4092-bda0-3639ad1faebc", ".json"),
            "application/json",
            fixture().to_string(),
        ),
        ("/v1/room", "application/json", room.to_string()),
        (
            "/v1/room/assets/logo.svg",
            "image/svg+xml",
            "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'/>".into(),
        ),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let output = tmp.path().join("linked.svg");
    let result = Command::new(env!("CARGO_BIN_EXE_nlh"))
        .arg("hand")
        .arg(format!(
            "{origin}/hand/{HAND}?step=2&theme=dark&layout=portrait&lang=es&ref=123"
        ))
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let svg = fs::read_to_string(output).unwrap();
    assert!(
        svg.contains("data:image/svg+xml;base64,"),
        "the room's logo"
    );
    assert!(svg.contains("#123456"), "the room's felt");
    assert!(svg.contains(">River Club</text>"));
    assert!(svg.contains(">river.example?123</text>"));
    assert!(svg.contains(r#"width="720" height="1280""#));
    assert!(svg.contains("Bote"), "the linked language");
}

#[test]
fn published_alias_and_dealer_action_share_the_badge_lane() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("hand.json");
    let output = tmp.path().join("check.svg");
    let mut hand = fixture();
    hand["seats"][0]["agent_alias"] = json!("Published Model");
    hand["actions"][2]["type"] = json!("check");
    fs::write(&input, hand.to_string()).unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_nlh"))
        .arg("hand")
        .arg(input)
        .args(["--step", "3", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let svg = fs::read_to_string(output).unwrap();
    assert!(svg.contains(">Published Model</text>"));
    assert!(svg.contains(">Check</text>"));
    // Dealer bounds: [-82, -60]; action bounds: [-54, 0].
    // The badge bottoms sit at -11, above the plate at +8.
    assert!(svg.contains(r#"<circle cx="-71" cy="-22" r="10""#));
    assert!(svg.contains(r#"<rect x="-54" y="-33" width="54" height="22""#));
}

#[test]
fn rejects_invalid_player_overrides_before_publishing() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("hand.json");
    let sidecar = tmp.path().join("players.json");
    let output = tmp.path().join("hand.svg");
    fs::write(&input, fixture().to_string()).unwrap();
    fs::write(tmp.path().join("fake.png"), "<svg/>").unwrap();
    for (version, id, players, message) in [
        (2, HAND, json!([]), "unsupported presentation version"),
        (1, ALICE, json!([]), "hand_id does not match"),
        (
            1,
            HAND,
            json!([{"seat":2,"display_name":"A"}]),
            "seat is not dealt",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"display_name":"A"},{"seat":0,"display_name":"B"}]),
            "duplicate seat",
        ),
        (
            1,
            HAND,
            json!([{"seat":0}]),
            "set display_name, avatar, or both",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"display_name":" " }]),
            "display_name must have",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"display_name":"A\n"}]),
            "no control",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"display_name":"é".repeat(49) }]),
            "display_name must have",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"avatar":"https://example.test/p.png"}]),
            "local PNG path",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"avatar":"data:image/png;base64,abc"}]),
            "local PNG path",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"avatar":"."}]),
            "not a regular file",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"avatar":"fake.png"}]),
            "expected a PNG",
        ),
        (
            1,
            HAND,
            json!([{"seat":0,"avatar":"missing.png"}]),
            "cannot read",
        ),
        (1, HAND, json!([{"seat":0,"name":"A"}]), "unknown field"),
    ] {
        fs::write(
            &sidecar,
            json!({"version":version,"hand_id":id,"players":players}).to_string(),
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_nlh"))
            .arg("hand")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .arg("--presentation")
            .arg(&sidecar)
            .output()
            .unwrap();
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains(message),
            "expected {message:?} in {stderr:?}"
        );
        assert!(!output.exists());
    }
}

#[test]
#[ignore = "requires a local FFmpeg with libx264 and ffprobe"]
fn renders_branded_mp4_with_and_without_commentary_and_audio() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("hand.json");
    let notes = tmp.path().join("notes.json");
    let output = tmp.path().join("edited hand.mp4");
    fs::write(&input, fixture().to_string()).unwrap();
    fs::write(
        &notes,
        json!({"version":1,"hand_id":HAND,"entries":[
            {"action_index":2,"at":"before","seat":0,"text":"Decisión editorial: pasar esta mano.","hold_ms":1200}
        ]})
        .to_string(),
    )
    .unwrap();
    let sidecar = write_presentation(tmp.path());

    let render = |commentary: bool, args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nlh"));
        command
            .arg("hand")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .args(["--lang", "es", "--presentation"])
            .arg(&sidecar);
        if commentary {
            command.arg("--commentary").arg(&notes);
        }
        command.args(args).output().unwrap()
    };
    let result = render(true, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("note: the cards of 2 of 2 players are still private"),
        "{stderr}"
    );
    let first = fs::read(&output).unwrap();
    let streams = probe(&output);
    assert_eq!(streams["streams"][0]["codec_name"], "h264");
    assert_eq!(streams["streams"][0]["pix_fmt"], "yuv420p");
    assert_eq!(streams["streams"][0]["width"], 1920);
    assert_eq!(streams["streams"][0]["height"], 1080);
    assert_eq!(streams["streams"][1]["codec_name"], "aac");

    assert!(!render(true, &[]).status.success());
    assert_eq!(fs::read(&output).unwrap(), first);

    let result = render(false, &["--force", "--mute", "--layout", "portrait"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let muted = probe(&output);
    assert_eq!(muted["streams"].as_array().unwrap().len(), 1);
    assert_eq!(muted["streams"][0]["codec_name"], "h264");
    assert_eq!(muted["streams"][0]["width"], 1080);
    assert_eq!(muted["streams"][0]["height"], 1920);
}

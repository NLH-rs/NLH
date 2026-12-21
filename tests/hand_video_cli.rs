//! Run with FFmpeg and ffprobe on PATH:
//! `cargo test --test hand_video_cli -- --ignored`.

use std::{fs, path::Path, process::Command};

use serde_json::{Value, json};

const HAND: &str = "0573547a-45b3-4092-bda0-3639ad1faebc";
const ALICE: &str = "53b98ea9-9064-4a55-8623-e9525661d19f";
const BOB: &str = "359ed5a4-ffe6-449c-85aa-7635bf5a8f89";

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
#[ignore = "requires a local FFmpeg with libx264 and ffprobe"]
fn renders_named_mp4_with_commentary_then_explicitly_replaces_it_muted() {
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

    let render = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_nlh"))
            .arg("hand")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .args(["--lang", "es", "--commentary"])
            .arg(&notes)
            .args(args)
            .output()
            .unwrap()
    };
    let result = render(&[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let first = fs::read(&output).unwrap();
    let streams = probe(&output);
    assert_eq!(streams["streams"][0]["codec_name"], "h264");
    assert_eq!(streams["streams"][0]["pix_fmt"], "yuv420p");
    assert_eq!(streams["streams"][1]["codec_name"], "aac");

    assert!(!render(&[]).status.success());
    assert_eq!(fs::read(&output).unwrap(), first);

    let result = render(&["--force", "--mute"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let muted = probe(&output);
    assert_eq!(muted["streams"].as_array().unwrap().len(), 1);
    assert_eq!(muted["streams"][0]["codec_name"], "h264");
}

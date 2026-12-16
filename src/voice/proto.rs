//! The data channel protocol (JSON text messages on the channel "nlh").

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Largest data channel message accepted from a client, in bytes.
pub(super) const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// Why the server ends a peer's session (`bye.reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Bye {
    /// The player left the table.
    NotSeated,
    /// The same player joined again.
    Replaced,
    /// The server is stopping.
    Shutdown,
}

/// A track of another peer, by its mid on the receiving connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct TrackView {
    pub mid: String,
    pub kind: &'static str,
}

/// Another peer of the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct PeerView {
    pub player: Uuid,
    pub mic: bool,
    pub cam: bool,
    pub tracks: Vec<TrackView>,
}

/// Server to client.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum ServerMsg<'a> {
    Offer { sdp: &'a str },
    Peers { peers: &'a [PeerView] },
    Bye { reason: Bye },
}

impl ServerMsg<'_> {
    pub(super) fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Client to server; anything else is ignored.
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum ClientMsg {
    Answer {
        sdp: String,
    },
    State {
        mic: bool,
        cam: bool,
    },
    /// Whether the client wants the others' video at all (default: yes). A
    /// client that hides the video (background tab, camera tiles off) says
    /// `false` and the server stops forwarding video to it; `true` resumes it
    /// with fresh keyframes.
    Video {
        enabled: bool,
    },
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_messages_match_the_documented_shape() {
        let player = Uuid::from_u128(7);
        let peers = [PeerView {
            player,
            mic: true,
            cam: false,
            tracks: vec![
                TrackView {
                    mid: "3".into(),
                    kind: "audio",
                },
                TrackView {
                    mid: "4".into(),
                    kind: "video",
                },
            ],
        }];
        let json: serde_json::Value =
            serde_json::from_str(&ServerMsg::Peers { peers: &peers }.to_json()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type":"peers","peers":[{
                "player": player.to_string(), "mic": true, "cam": false,
                "tracks":[{"mid":"3","kind":"audio"},{"mid":"4","kind":"video"}]}]})
        );
        assert_eq!(
            ServerMsg::Bye {
                reason: Bye::NotSeated
            }
            .to_json(),
            r#"{"type":"bye","reason":"not_seated"}"#
        );
        assert_eq!(
            ServerMsg::Offer { sdp: "v=0" }.to_json(),
            r#"{"type":"offer","sdp":"v=0"}"#
        );
    }

    #[test]
    fn client_messages_parse_and_unknown_ones_are_tolerated() {
        let state: ClientMsg =
            serde_json::from_str(r#"{"type":"state","mic":true,"cam":false}"#).unwrap();
        assert_eq!(
            state,
            ClientMsg::State {
                mic: true,
                cam: false
            }
        );
        let answer: ClientMsg = serde_json::from_str(r#"{"type":"answer","sdp":"x"}"#).unwrap();
        assert_eq!(answer, ClientMsg::Answer { sdp: "x".into() });
        let other: ClientMsg = serde_json::from_str(r#"{"type":"offer","sdp":"x"}"#).unwrap();
        assert_eq!(other, ClientMsg::Unknown);
        let video: ClientMsg = serde_json::from_str(r#"{"type":"video","enabled":false}"#).unwrap();
        assert_eq!(video, ClientMsg::Video { enabled: false });
        assert!(serde_json::from_str::<ClientMsg>("nonsense").is_err());
    }
}

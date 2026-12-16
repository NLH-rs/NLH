//! `[voice]`: the WebRTC SFU for table voice and video chat (see
//! [`crate::voice`]).

use std::net::SocketAddr;

use serde::Deserialize;

use super::Errs;

/// Most peers `voice.max_peers` may allow (each costs a few hundred KiB at
/// peak; the cap keeps a typo from exhausting memory).
pub const MAX_VOICE_PEERS: usize = 5000;
/// Most `voice.max_video_kbps` may allow.
pub const MAX_VIDEO_KBPS: u32 = 8000;

/// `[voice]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceConfig {
    /// Serve `POST .../voice` and run the SFU. Unset (the default) means on
    /// as soon as `public_addr` is set, off without it; `false` turns it off
    /// even with an address, `true` makes a missing address a config error.
    /// When off the routes are not registered (plain 404) and no UDP socket
    /// is opened.
    pub enabled: Option<bool>,
    /// Local address the SFU binds (one UDP socket for all peers; with `tcp`,
    /// a TCP listener on the same address and port).
    pub udp_bind: String,
    /// Also accept ICE-TCP (RFC 6544, RFC 4571 framing) on the same address
    /// and port as `udp_bind`/`public_addr`, for browsers whose network
    /// blocks UDP. UDP stays preferred. Needs the TCP port published too.
    pub tcp: bool,
    /// The address browsers send media to: your server's public IP and the
    /// published UDP port, not a Docker-internal address. Setting it turns
    /// voice on (unless `enabled = false`); becomes the ICE host candidate.
    /// `NLH_VOICE_PUBLIC_ADDR` overrides it.
    pub public_addr: Option<SocketAddr>,
    /// Allow voice at tables whose asset is not play chips. Off by default:
    /// talking at real-money tables enables collusion.
    pub real_money: bool,
    /// Most simultaneous peers (connections) across all rooms; further joins
    /// get 503 `voice_full`.
    pub max_peers: usize,
    /// Cap on the video bitrate each browser sends, in kbit/s (`b=AS` of the
    /// answer). Every video stream is forwarded to up to eight other players,
    /// so this bounds the server's upstream: peers x 8 x this. `0` leaves it
    /// to the browser.
    pub max_video_kbps: u32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            udp_bind: "0.0.0.0:3478".into(),
            tcp: true,
            public_addr: None,
            real_money: false,
            max_peers: 100,
            max_video_kbps: 400,
        }
    }
}

impl VoiceConfig {
    /// Whether voice chat runs: `enabled` when set, else whether
    /// `public_addr` is.
    pub fn is_on(&self) -> bool {
        self.enabled.unwrap_or(self.public_addr.is_some())
    }

    pub(super) fn validate(&self, e: &mut Errs) {
        if !self.is_on() {
            return;
        }
        if self.udp_bind.parse::<SocketAddr>().is_err() {
            e.push(
                "voice.udp_bind",
                "must be a socket address such as 0.0.0.0:3478",
            );
        }
        match self.public_addr {
            None => e.push(
                "voice.public_addr",
                "is required when voice is enabled (your public IP and UDP port, e.g. 203.0.113.7:3478; or set NLH_VOICE_PUBLIC_ADDR)",
            ),
            Some(a) if a.port() == 0 || a.ip().to_canonical().is_unspecified() => e.push(
                "voice.public_addr",
                "must be a concrete address and port, not 0.0.0.0 or port 0",
            ),
            Some(_) => {}
        }
        if self.max_video_kbps > MAX_VIDEO_KBPS {
            e.push(
                "voice.max_video_kbps",
                format!("must be at most {MAX_VIDEO_KBPS} (0 = no cap)"),
            );
        }
        if !(1..=MAX_VOICE_PEERS).contains(&self.max_peers) {
            e.push(
                "voice.max_peers",
                format!("must be between 1 and {MAX_VOICE_PEERS}"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    fn errors(toml: &str) -> Vec<String> {
        Config::from_toml_str(toml)
            .expect("parses")
            .validate()
            .err()
            .map(|e| e.0.iter().map(|c| c.to_string()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn off_without_an_address_and_needs_nothing() {
        let cfg = Config::default();
        assert!(!cfg.voice.is_on() && !cfg.voice.real_money);
        assert_eq!(cfg.voice.max_peers, 100);
        assert!(cfg.voice.tcp);
        assert!(errors("[voice]\nmax_peers = 0").is_empty());
        assert!(errors("[voice]\nenabled = false\nmax_peers = 0").is_empty());
    }

    #[test]
    fn on_by_default_once_the_address_is_set() {
        let on =
            Config::from_toml_str("[voice]\npublic_addr = \"203.0.113.7:3478\"").expect("parses");
        assert!(on.voice.is_on());
        assert!(on.validate().is_ok());
        let off =
            Config::from_toml_str("[voice]\nenabled = false\npublic_addr = \"203.0.113.7:3478\"")
                .expect("parses");
        assert!(!off.voice.is_on());
        // Checked as soon as the address turns voice on.
        let e = errors("[voice]\npublic_addr = \"203.0.113.7:3478\"\nmax_peers = 0");
        assert!(e.iter().any(|m| m.contains("voice.max_peers")), "{e:?}");
    }

    #[test]
    fn enabled_requires_a_concrete_public_addr() {
        let e = errors("[voice]\nenabled = true");
        assert!(e.iter().any(|m| m.contains("voice.public_addr")), "{e:?}");
        for bad in ["0.0.0.0:3478", "[::]:3478", "203.0.113.7:0"] {
            let e = errors(&format!("[voice]\nenabled = true\npublic_addr = \"{bad}\""));
            assert!(e.iter().any(|m| m.contains("voice.public_addr")), "{bad}");
        }
        let ok = "[voice]\nenabled = true\npublic_addr = \"203.0.113.7:3478\"";
        assert!(errors(ok).is_empty());
        assert!(Config::from_toml_str("[voice]\npublic_addr = \"nonsense\"").is_err());
    }

    #[test]
    fn tcp_fallback_is_on_by_default_and_can_be_turned_off() {
        let on = "[voice]\npublic_addr = \"203.0.113.7:3478\"";
        assert!(Config::from_toml_str(on).expect("parses").voice.tcp);
        let off = format!("{on}\ntcp = false");
        let cfg = Config::from_toml_str(&off).expect("parses");
        assert!(!cfg.voice.tcp && cfg.validate().is_ok());
        assert!(Config::from_toml_str(&format!("{on}\ntcp = \"yes\"")).is_err());
    }

    #[test]
    fn bind_and_capacity_are_checked() {
        let e = errors(
            "[voice]\nenabled = true\npublic_addr = \"203.0.113.7:3478\"\nudp_bind = \"x\"\nmax_peers = 0",
        );
        assert!(e.iter().any(|m| m.contains("voice.udp_bind")), "{e:?}");
        assert!(e.iter().any(|m| m.contains("voice.max_peers")), "{e:?}");
    }
}

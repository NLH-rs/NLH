//! Shared artwork and replay timeline for HTTP exports and local video.

mod art;
mod avatar;
pub(crate) mod replay;
mod table;

use crate::poker::MAX_SEATS;
use crate::{
    config::Config,
    history::{HandDetail, HandRoom},
};
use replay::Frame;

pub(crate) use art::{Board, CardBrand, benchmarks, escape, png};
pub(crate) use table::{HandStyle, hand, valid_accent};

#[derive(Clone, Copy, Default)]
pub(crate) struct Presentation<'a> {
    pub(crate) name: Option<&'a str>,
    pub(crate) avatar: Option<&'a str>,
}

pub(crate) const WIDTH: u32 = 1200;
pub(crate) const HEIGHT: u32 = 630;

pub(crate) fn site_host(url: &reqwest::Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.into(),
    })
}

pub(crate) fn room_brand(config: &Config) -> HandRoom {
    HandRoom {
        name: config.room.name.clone(),
        website: config.room.website.clone().or_else(|| {
            config
                .server
                .public_url
                .as_deref()
                .or(config.server.web_url.as_deref())
                .and_then(|raw| reqwest::Url::parse(raw).ok())
                .and_then(|url| site_host(&url))
        }),
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Layout {
    #[default]
    Landscape,
    Portrait,
}

impl Layout {
    pub(crate) const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Landscape => (WIDTH, HEIGHT),
            Self::Portrait => (720, 1280),
        }
    }

    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Landscape => "landscape",
            Self::Portrait => "portrait",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Language {
    #[default]
    En,
    Es,
}

impl Language {
    pub(crate) fn parse(tag: &str) -> Self {
        if tag
            .split('-')
            .next()
            .is_some_and(|tag| tag.eq_ignore_ascii_case("es"))
        {
            Self::Es
        } else {
            Self::En
        }
    }

    pub(crate) fn text<T>(self, en: T, es: T) -> T {
        match self {
            Self::En => en,
            Self::Es => es,
        }
    }

    pub(crate) fn code(self) -> &'static str {
        self.text("en", "es")
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Caption<'a> {
    pub(crate) speaker: &'a str,
    pub(crate) text: &'a str,
    pub(crate) seat: usize,
}

pub(crate) fn hand_png(
    detail: &HandDetail,
    frame: Frame<'_>,
    lang: Language,
    caption: Option<Caption<'_>>,
    style: HandStyle<'_>,
    players: &[Presentation<'_>; MAX_SEATS],
) -> Result<Vec<u8>, String> {
    png(&hand(detail, frame, lang, caption, style, players))
}

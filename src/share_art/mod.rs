//! Shared artwork and replay timeline for HTTP exports and local video.

mod art;
pub(crate) mod replay;

use crate::history::HandDetail;
use replay::Frame;

pub(crate) use art::{benchmarks, escape, hand, png};

pub(crate) const WIDTH: u32 = 1200;
pub(crate) const HEIGHT: u32 = 630;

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
) -> Result<Vec<u8>, String> {
    png(&hand(detail, frame, lang, caption))
}

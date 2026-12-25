//! Words printed on pictures, in the languages of the web client.
//! `locales.json` holds one [`Words`] per language tag.

use std::{collections::BTreeMap, ops::Deref, sync::LazyLock};

use serde::Deserialize;

use crate::poker::{
    engine::{LoggedKind, Street},
    evaluator::{self, HandCategory},
};

static CATALOG: LazyLock<BTreeMap<String, Words>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("locales.json")).expect("locales.json matches Words")
});

const FALLBACK: &str = "en";

/// Everything a picture can say.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Words {
    actions: Actions,
    streets: Streets,
    pub(crate) result: String,
    pub(crate) pot: String,
    /// The engine credit on the felt.
    pub(crate) credit: String,
    pub(crate) who_wins: String,
    hand: String,
    open: String,
    made: Made,
    /// Singular rank names, deuce first.
    rank: [String; 13],
    /// Plural rank names, deuce first.
    ranks: [String; 13],
    pub(crate) board: BoardWords,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actions {
    small_blind: String,
    big_blind: String,
    ante: String,
    fold: String,
    check: String,
    call: String,
    bet: String,
    raise: String,
    all_in: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Streets {
    preflop: String,
    flop: String,
    turn: String,
    river: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Made {
    high_card: String,
    pair: String,
    two_pair: String,
    three_of_a_kind: String,
    straight: String,
    flush: String,
    full_house: String,
    four_of_a_kind: String,
    straight_flush: String,
    royal_flush: String,
}

/// Words of the leaderboard card.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BoardWords {
    pub(crate) title: String,
    pub(crate) empty: String,
    range: String,
    pub(crate) all: String,
    pub(crate) agent: String,
    pub(crate) models: String,
    pub(crate) player: String,
    pub(crate) hands: String,
    pub(crate) min_hands: String,
    pub(crate) net: String,
}

/// A language of the catalog.
#[derive(Clone, Copy)]
pub(crate) struct Language {
    code: &'static str,
    words: &'static Words,
}

impl Default for Language {
    fn default() -> Self {
        Self::exact(FALLBACK).expect("the catalog has the fallback")
    }
}

impl Deref for Language {
    type Target = Words;

    fn deref(&self) -> &Words {
        self.words
    }
}

impl Language {
    fn exact(tag: &str) -> Option<Self> {
        CATALOG
            .iter()
            .find(|(code, _)| code.eq_ignore_ascii_case(tag))
            .map(|(code, words)| Self { code, words })
    }

    /// The closest language for a BCP 47 tag, as the web client picks it: the
    /// tag itself, then its primary language, then English.
    pub(crate) fn parse(tag: &str) -> Self {
        let primary = tag.split(['-', '_']).next().unwrap_or_default();
        let primary = match primary.to_ascii_lowercase().as_str() {
            "fil" => "tl",
            "in" => "id",
            _ => primary,
        };
        Self::exact(tag)
            .or_else(|| Self::exact(primary))
            .or_else(|| {
                CATALOG
                    .keys()
                    .find(|code| {
                        code.split('-')
                            .next()
                            .is_some_and(|code| code.eq_ignore_ascii_case(primary))
                    })
                    .and_then(|code| Self::exact(code))
            })
            .unwrap_or_default()
    }

    pub(crate) fn words(self) -> &'static Words {
        self.words
    }

    pub(crate) fn code(self) -> &'static str {
        self.code
    }

    pub(crate) fn rtl(self) -> bool {
        matches!(self.code, "fa" | "ur")
    }

    /// A word and its figure in reading order. Pictures lay out every line from
    /// left to right, so the figure comes first where words run to the left.
    pub(crate) fn figure(self, word: &str, figure: &str) -> String {
        self.pair(word, " ", figure)
    }

    /// Like [`Self::figure`], with something else than a space in between.
    pub(crate) fn pair(self, word: &str, between: &str, figure: &str) -> String {
        if self.rtl() {
            format!("{figure}{between}{word}")
        } else {
            format!("{word}{between}{figure}")
        }
    }

    pub(crate) fn action(self, kind: LoggedKind) -> &'static str {
        let actions = &self.words.actions;
        match kind {
            LoggedKind::SmallBlind => &actions.small_blind,
            LoggedKind::BigBlind => &actions.big_blind,
            LoggedKind::Ante => &actions.ante,
            LoggedKind::Fold => &actions.fold,
            LoggedKind::Check => &actions.check,
            LoggedKind::Call => &actions.call,
            LoggedKind::Bet => &actions.bet,
            LoggedKind::Raise => &actions.raise,
            LoggedKind::AllIn => &actions.all_in,
        }
    }

    pub(crate) fn street(self, street: Street) -> &'static str {
        let streets = &self.words.streets;
        match street {
            Street::Preflop => &streets.preflop,
            Street::Flop => &streets.flop,
            Street::Turn => &streets.turn,
            Street::River => &streets.river,
        }
    }

    pub(crate) fn hand(self, number: u64) -> String {
        self.words.hand.replace("{number}", &number.to_string())
    }

    pub(crate) fn open(self, number: u64) -> String {
        self.words.open.replace("{number}", &number.to_string())
    }

    pub(crate) fn range(self, start: u64, end: u64, total: u64) -> String {
        self.words
            .board
            .range
            .replace("{start}", &start.to_string())
            .replace("{end}", &end.to_string())
            .replace("{total}", &total.to_string())
    }

    /// Names a made hand from its five cards, e.g. "Full house, Kings over
    /// Tens".
    pub(crate) fn made(self, best: [u8; 5]) -> String {
        let words = self.words;
        let score = evaluator::rank_cards(&best);
        let rank = |place: u32| ((score >> (16 - 4 * place)) & 15) as usize;
        let (one, many) = (|i| &*words.rank[rank(i)], |i| &*words.ranks[rank(i)]);
        let made = &words.made;
        match evaluator::category(score) {
            HandCategory::HighCard => made.high_card.replace("{rank}", one(0)),
            HandCategory::Pair => made.pair.replace("{rank}", many(0)),
            HandCategory::TwoPair => made
                .two_pair
                .replace("{high}", many(0))
                .replace("{low}", many(1)),
            HandCategory::ThreeOfAKind => made.three_of_a_kind.replace("{rank}", many(0)),
            HandCategory::Straight => made.straight.replace("{rank}", one(0)),
            HandCategory::Flush => made.flush.replace("{rank}", one(0)),
            HandCategory::FullHouse => made
                .full_house
                .replace("{three}", many(0))
                .replace("{two}", many(1)),
            HandCategory::FourOfAKind => made.four_of_a_kind.replace("{rank}", many(0)),
            HandCategory::StraightFlush if rank(0) == 12 => made.royal_flush.clone(),
            HandCategory::StraightFlush => made.straight_flush.replace("{rank}", one(0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_pick_the_closest_language() {
        for (tag, code) in [
            ("es-419", "es"),
            ("ES", "es"),
            ("zh", "zh-CN"),
            ("zh-Hant-TW", "zh-CN"),
            ("pt", "pt-BR"),
            ("pt-br", "pt-BR"),
            ("fil-PH", "tl"),
            ("in", "id"),
            ("xx", "en"),
            ("", "en"),
        ] {
            assert_eq!(Language::parse(tag).code(), code, "{tag}");
        }
        assert_eq!(CATALOG.len(), 20);
    }

    #[test]
    fn made_hands_are_named_in_every_language() {
        // Deuces of clubs are 0; a suit has 13 cards.
        let full = [11, 24, 37, 8, 21];
        assert_eq!(
            Language::default().made(full),
            "Full house, Kings over Tens"
        );
        assert_eq!(Language::default().made([12, 11, 10, 9, 8]), "Royal flush");
        assert_eq!(
            Language::default().made([3, 2, 1, 0, 12]),
            "Straight flush, Five high"
        );
        for code in CATALOG.keys() {
            let lang = Language::parse(code);
            for name in [
                lang.made(full),
                lang.made([0, 13, 1, 14, 5]),
                lang.made([0, 13, 26, 14, 5]),
                lang.open(7),
                lang.hand(7),
                lang.range(1, 2, 3),
            ] {
                assert!(!name.contains(['{', '}']), "{code}: {name}");
            }
        }
    }
}

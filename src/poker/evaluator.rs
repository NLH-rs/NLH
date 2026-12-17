//! Direct best-five-of-seven evaluator for Hold'em.

use serde::{Deserialize, Serialize};

const CATEGORY_SHIFT: u32 = 20;

/// The kind of a made hand, weakest first. A royal flush is a straight flush.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HandCategory {
    HighCard,
    Pair,
    TwoPair,
    ThreeOfAKind,
    Straight,
    Flush,
    FullHouse,
    FourOfAKind,
    StraightFlush,
}

/// The category of a score returned by [`rank`].
pub(crate) fn category(score: u32) -> HandCategory {
    match score >> CATEGORY_SHIFT {
        0 => HandCategory::HighCard,
        1 => HandCategory::Pair,
        2 => HandCategory::TwoPair,
        3 => HandCategory::ThreeOfAKind,
        4 => HandCategory::Straight,
        5 => HandCategory::Flush,
        6 => HandCategory::FullHouse,
        7 => HandCategory::FourOfAKind,
        _ => HandCategory::StraightFlush,
    }
}

/// Ranks seven distinct cards (0..52, suit-major, deuce first).
///
/// Larger is better. The category occupies bits 20 and above (0 for high
/// card through 8 for straight flush), followed by five rank nibbles in
/// tie-break order, most significant first. Unused nibbles are zero.
pub(super) fn rank(cards: [u8; 7]) -> u32 {
    rank_cards(&cards)
}

/// Scores up to seven distinct cards. For fewer than five cards, the
/// category is still meaningful but missing kickers are left as zero.
pub(crate) fn rank_cards(cards: &[u8]) -> u32 {
    let mut suits = [0u16; 4];
    for &card in cards {
        suits[(card / 13) as usize] |= 1 << (card % 13);
    }

    // Five cards of one suit have distinct ranks. The remaining cards
    // cannot make quads or a full house, so the best hand is in this suit.
    for suit in suits {
        if suit.count_ones() >= 5 {
            if let Some(high) = straight_high(suit) {
                return (8 << CATEGORY_SHIFT) | (high << 16);
            }
            return (5 << CATEGORY_SHIFT) | top::<5>(suit);
        }
    }

    let [a, b, c, d] = suits;
    let ab = a | b;
    let cd = c | d;
    let all = ab | cd;

    // A straight uses five distinct ranks, leaving too few cards for
    // either quads or a full house.
    if let Some(high) = straight_high(all) {
        return (4 << CATEGORY_SHIFT) | (high << 16);
    }

    let ab_pair = a & b;
    let cd_pair = c & d;
    let quads = ab_pair & cd_pair;
    if quads != 0 {
        return (7 << CATEGORY_SHIFT) | (highest(quads) << 16) | top::<1>(all ^ quads) >> 4;
    }

    // These masks contain ranks appearing at least two or three times.
    let pairs = ab_pair | cd_pair | (ab & cd);
    let trips = (ab_pair & cd) | (cd_pair & ab);
    if trips != 0 {
        let three = highest(trips);
        let bit = 1 << three;
        let other_pairs = pairs ^ bit;
        if other_pairs != 0 {
            return (6 << CATEGORY_SHIFT) | (three << 16) | top::<1>(other_pairs) >> 4;
        }
        return (3 << CATEGORY_SHIFT) | (three << 16) | top::<2>(all ^ bit) >> 4;
    }

    if pairs != 0 {
        let first = highest(pairs);
        let first_bit = 1 << first;
        let other_pairs = pairs ^ first_bit;
        if other_pairs != 0 {
            let second = highest(other_pairs);
            let rest = all ^ first_bit ^ (1 << second);
            return (2 << CATEGORY_SHIFT) | (first << 16) | (second << 12) | top::<1>(rest) >> 8;
        }
        return (1 << CATEGORY_SHIFT) | (first << 16) | top::<3>(all ^ first_bit) >> 4;
    }

    top::<5>(all)
}

/// The five cards that make up the best hand of seven, most significant
/// first: the cards of the made pattern (quads, trips, pairs, in rank order)
/// and then the kickers; for straights and straight flushes from the high card
/// down (the ace plays low in the wheel, so it comes last); for a flush from
/// the highest card down.
///
/// Of equal cards the lowest suit is taken; they make the same hand.
pub(super) fn best_five(cards: [u8; 7]) -> [u8; 5] {
    let score = rank(cards);
    let kind = score >> CATEGORY_SHIFT;
    // The tiebreak nibbles, most significant first.
    let tie = |i: u32| ((score >> (16 - 4 * i)) & 15) as u8;
    let flush_suit = (0..4u8).find(|&suit| cards.iter().filter(|&&c| c / 13 == suit).count() >= 5);
    let mut sorted = cards;
    sorted.sort_unstable();
    let mut chosen = [0u8; 5];
    let mut len = 0;
    // Takes `count` unused cards of `rank` (of `suit` if given).
    let mut take = |rank: u8, count: usize, suit: Option<u8>| {
        let wanted = sorted
            .iter()
            .filter(|&&card| card % 13 == rank && suit.is_none_or(|s| card / 13 == s))
            .take(count);
        for &card in wanted {
            chosen[len] = card;
            len += 1;
        }
    };
    // Ranks of a straight with the given high card, highest first.
    let run = |high: u8| -> [u8; 5] {
        if high == 3 {
            [3, 2, 1, 0, 12]
        } else {
            [high, high - 1, high - 2, high - 3, high - 4]
        }
    };
    match kind {
        8 => run(tie(0)).iter().for_each(|&r| take(r, 1, flush_suit)),
        7 => {
            take(tie(0), 4, None);
            take(tie(1), 1, None);
        }
        6 => {
            take(tie(0), 3, None);
            take(tie(1), 2, None);
        }
        5 => (0..5).for_each(|i| take(tie(i), 1, flush_suit)),
        4 => run(tie(0)).iter().for_each(|&r| take(r, 1, None)),
        3 => {
            take(tie(0), 3, None);
            take(tie(1), 1, None);
            take(tie(2), 1, None);
        }
        2 => {
            take(tie(0), 2, None);
            take(tie(1), 2, None);
            take(tie(2), 1, None);
        }
        1 => {
            take(tie(0), 2, None);
            (1..4).for_each(|i| take(tie(i), 1, None));
        }
        _ => (0..5).for_each(|i| take(tie(i), 1, None)),
    }
    debug_assert_eq!(len, 5, "a best hand has five cards");
    chosen
}

#[inline]
fn straight_high(mask: u16) -> Option<u32> {
    // A bit survives at the low end of each run of five consecutive ranks.
    let adjacent = mask & (mask >> 1);
    let runs = adjacent & (adjacent >> 2) & (mask >> 4);
    if runs != 0 {
        Some(highest(runs) + 4)
    } else if mask & 0x100f == 0x100f {
        Some(3) // Ace through five; the five plays high.
    } else {
        None
    }
}

#[inline]
fn highest(mask: u16) -> u32 {
    15 - mask.leading_zeros()
}

/// Packs the N highest ranks into the leftmost N tiebreak nibbles.
#[inline]
fn top<const N: usize>(mut mask: u16) -> u32 {
    let mut result = 0;
    for i in 0..N {
        if mask == 0 {
            break;
        }
        let rank = highest(mask);
        result |= rank << (16 - 4 * i);
        mask ^= 1 << rank;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{best_five, rank};

    fn hand(text: &str) -> [u8; 7] {
        let mut cards = [0; 7];
        for (card, token) in cards.iter_mut().zip(text.split_ascii_whitespace()) {
            let bytes = token.as_bytes();
            let rank = b"23456789TJQKA"
                .iter()
                .position(|&r| r == bytes[0])
                .unwrap();
            let suit = b"cdhs".iter().position(|&s| s == bytes[1]).unwrap();
            *card = (13 * suit + rank) as u8;
        }
        cards
    }

    fn unpack(score: u32) -> [u8; 6] {
        [20, 16, 12, 8, 4, 0].map(|shift| ((score >> shift) & 15) as u8)
    }

    #[test]
    fn categories_and_tiebreaks() {
        let cases = [
            ("Ac Kd Jh 9s 7c 4h 2d", [0, 12, 11, 9, 7, 5]),
            ("Ac Ad Ks Jh 9d 7c 2h", [1, 12, 11, 9, 7, 0]),
            ("Ac Ad Ks Kh Qc Qd 2h", [2, 12, 11, 10, 0, 0]), // third pair supplies kicker
            ("Ac Ad As Jc 9d 7s 2h", [3, 12, 9, 7, 0, 0]),
            ("Ac 2d 3h 4s 5c 9d Td", [4, 3, 0, 0, 0, 0]), // wheel
            ("Ac 2d 3h 4s 5c 6d 7h", [4, 5, 0, 0, 0, 0]), // wheel and longer run
            ("2c 5c 7c 9c Jc Kc Ac", [5, 12, 11, 9, 7, 5]), // seven-card flush
            ("2c 5c 7c 9c Kc 6d 8h", [5, 11, 7, 5, 3, 0]), // also an off-suit straight
            ("Ac Ad As Kc Kd Kh 2h", [6, 12, 11, 0, 0, 0]), // two sets of trips
            ("Kc Kd Kh Ac Ad Qc Qd", [6, 11, 12, 0, 0, 0]), // choose higher pair
            ("2c 2d 2h 2s Ac Kd Qc", [7, 0, 12, 0, 0, 0]),
            ("Ac 2c 3c 4c 5c 6d 7h", [8, 3, 0, 0, 0, 0]), // suited wheel, higher off-suit run
            ("7c 8c 9c Tc Jc Qc Kc", [8, 11, 0, 0, 0, 0]), // best of three suited runs
        ];
        for (text, expected) in cases {
            assert_eq!(unpack(rank(hand(text))), expected, "{text}");
        }
    }

    #[test]
    fn numeric_order_and_suit_independent_ties() {
        for (lower, higher) in [
            ("Ac Kd Jh 9s 7c 4h 2d", "Ac Kd Jh 9s 8c 4h 2d"),
            ("Ac Ad Ks Jh 9d 7c 2h", "Ac Ad Ks Jh Td 7c 2h"),
            ("Ac Ad Ks Kh Jc Jd 2h", "Ac Ad Ks Kh Qc Qd 2h"),
            ("Ac Ad As Jc 8d 7s 2h", "Ac Ad As Jc 9d 7s 2h"),
            ("Ac 2d 3h 4s 5c 9d Td", "2c 3d 4h 5s 6c 9d Td"),
            ("Ac Kc Jc 9c 7c 4h 2d", "Ac Kc Jc 9c 8c 4h 2d"),
            ("Ac Ad As Qc Qd 4h 2d", "Ac Ad As Kc Kd 4h 2d"),
            ("2c 2d 2h 2s Kc Qd Jc", "2c 2d 2h 2s Ac Qd Jc"),
            ("Ac 2c 3c 4c 5c 9d Th", "2c 3c 4c 5c 6c 9d Th"),
            ("Ac Kd Qh Js 9c 4h 2d", "2c 2d 7h 5s 4c 3h 8d"),
        ] {
            assert!(
                rank(hand(lower)) < rank(hand(higher)),
                "{lower} vs {higher}"
            );
        }
        assert_eq!(
            rank(hand("Ac Ad Ks Kh Qc 5d 4h")),
            rank(hand("2s 3c Qh Ks Kd Ah As"))
        );
    }

    // Independent five-card evaluator: count cards, sort by (frequency,
    // rank), and compare the resulting tuples rather than packed integers.
    fn oracle_five(cards: [u8; 5]) -> [u8; 6] {
        let mut counts = [0; 13];
        let mut ranks = cards.map(|card| card % 13);
        for r in ranks {
            counts[r as usize] += 1;
        }
        ranks.sort_unstable_by_key(|&r| (counts[r as usize], r));
        ranks.reverse();
        let [a, b, c, d, e] = ranks;
        let straight = if ranks == [12, 3, 2, 1, 0] {
            Some(3)
        } else if ranks.windows(2).all(|pair| pair[0] == pair[1] + 1) {
            Some(a)
        } else {
            None
        };
        let flush = cards.iter().all(|&card| card / 13 == cards[0] / 13);
        match (counts[a as usize], flush, straight) {
            (_, true, Some(high)) => [8, high, 0, 0, 0, 0],
            (4, _, _) => [7, a, e, 0, 0, 0],
            (3, _, _) if d == e => [6, a, d, 0, 0, 0],
            (_, true, _) => [5, a, b, c, d, e],
            (_, _, Some(high)) => [4, high, 0, 0, 0, 0],
            (3, _, _) => [3, a, d, e, 0, 0],
            (2, _, _) if c == d => [2, a, c, e, 0, 0],
            (2, _, _) => [1, a, c, d, e, 0],
            _ => [0, a, b, c, d, e],
        }
    }

    fn oracle_seven(cards: [u8; 7]) -> [u8; 6] {
        let mut best = [0; 6];
        for skip_a in 0..7 {
            for skip_b in skip_a + 1..7 {
                let mut five = [0; 5];
                let mut len = 0;
                for (i, card) in cards.into_iter().enumerate() {
                    if i != skip_a && i != skip_b {
                        five[len] = card;
                        len += 1;
                    }
                }
                best = best.max(oracle_five(five));
            }
        }
        best
    }

    #[test]
    fn deterministic_sample_matches_best_of_twenty_one() {
        let mut state = 0x3a8d_6c5b_u32;
        for _ in 0..40_000 {
            let mut used = 0u64;
            let mut cards = [0; 7];
            for card in &mut cards {
                loop {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    let candidate = (state % 52) as u8;
                    let bit = 1 << candidate;
                    if used & bit == 0 {
                        used |= bit;
                        *card = candidate;
                        break;
                    }
                }
            }
            let actual = rank(cards);
            assert_eq!(unpack(actual), oracle_seven(cards), "{cards:?}");
            cards.reverse();
            assert_eq!(rank(cards), actual, "{cards:?}");

            let best = best_five(cards);
            assert_eq!(oracle_five(best), oracle_seven(cards), "{cards:?}");
            assert!(best.iter().all(|c| cards.contains(c)), "{cards:?} {best:?}");
            let mut distinct = best;
            distinct.sort_unstable();
            assert!(distinct.windows(2).all(|w| w[0] != w[1]), "{best:?}");
        }
    }

    #[test]
    fn the_best_five_are_listed_in_the_order_of_the_hand() {
        let names = |text: &str| -> Vec<String> {
            best_five(hand(text))
                .iter()
                .map(|&c| {
                    format!(
                        "{}{}",
                        "23456789TJQKA".as_bytes()[(c % 13) as usize] as char,
                        "cdhs".as_bytes()[(c / 13) as usize] as char
                    )
                })
                .collect()
        };
        // Kickers after the pattern, pairs high to low, kicker from the third pair.
        assert_eq!(
            names("Ac Ad Ks Kh Qc Qd 2h"),
            ["Ac", "Ad", "Kh", "Ks", "Qc"]
        );
        assert_eq!(
            names("2c 5c 7c 9c Jc Kc Ac"),
            ["Ac", "Kc", "Jc", "9c", "7c"]
        );
        assert_eq!(
            names("Ac 2d 3h 4s 5c 9d Td"),
            ["5c", "4s", "3h", "2d", "Ac"]
        );
        assert_eq!(
            names("Ac 2c 3c 4c 5c 6d 7h"),
            ["5c", "4c", "3c", "2c", "Ac"]
        );
        assert_eq!(
            names("7c 8c 9c Tc Jc Qc Kc"),
            ["Kc", "Qc", "Jc", "Tc", "9c"]
        );
        assert_eq!(
            names("Kc Kd Kh Ac Ad Qc Qd"),
            ["Kc", "Kd", "Kh", "Ac", "Ad"]
        );
        assert_eq!(
            names("2c 2d 2h 2s Ac Kd Qc"),
            ["2c", "2d", "2h", "2s", "Ac"]
        );
        assert_eq!(
            names("Ac Kd Jh 9s 7c 4h 2d"),
            ["Ac", "Kd", "Jh", "9s", "7c"]
        );
    }
}

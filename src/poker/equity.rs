//! Exact win probability of known hands, for pictures of finished hands.

use std::thread;

use super::{evaluator::rank_cards, rng};

const BOARD: usize = 5;

/// Each hand's share of the pots over every possible runout of `board`; tied
/// hands share. `dead` cards cannot come. Needs at least two hands, a board of
/// at most five cards and distinct cards throughout.
pub(crate) fn equities(hands: &[[u8; 2]], board: &[u8], dead: &[u8]) -> Vec<f64> {
    let used = hands
        .iter()
        .flatten()
        .chain(board)
        .chain(dead)
        .fold(0u64, |used, &card| used | 1 << card);
    let deck: Vec<u8> = (0..52).filter(|card| used & 1 << card == 0).collect();
    let missing = BOARD - board.len();
    let mut cards = [0; 7];
    cards[2..2 + board.len()].copy_from_slice(board);
    let run = |first: Option<usize>| {
        let mut tally = Tally::new(hands, cards);
        match first {
            Some(first) => {
                tally.cards[2 + board.len()] = deck[first];
                tally.deal(&deck[first + 1..], missing - 1);
            }
            None => tally.score(),
        }
        tally
    };
    if missing == 0 {
        return run(None).shares();
    }
    // Split by the first missing card; low ones have the most runouts, so deal
    // them out like cards instead of cutting the deck.
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(deck.len());
    let total = thread::scope(|scope| {
        let (deck, run) = (&deck, &run);
        let parts: Vec<_> = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    (worker..deck.len())
                        .step_by(workers)
                        .map(|first| run(Some(first)))
                        .reduce(Tally::add)
                })
            })
            .collect();
        parts
            .into_iter()
            .filter_map(|part| part.join().expect("equity worker"))
            .reduce(Tally::add)
    });
    total.map(Tally::shares).unwrap_or_default()
}

/// The share of the pot `hole` wins against `opponents` unknown hands on
/// `board`, estimated from `samples` random deals.
pub(crate) fn against_random(hole: [u8; 2], board: &[u8], opponents: usize, samples: u32) -> f64 {
    let mut deck: Vec<u8> = (0..52)
        .filter(|card| !hole.contains(card) && !board.contains(card))
        .collect();
    let missing = BOARD - board.len();
    let needed = missing + 2 * opponents;
    // SplitMix64: speed matters here and secrecy does not.
    let mut state = rng::below(usize::MAX) as u64;
    let mut below = |n: usize| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    };
    let mut won = 0.0;
    for _ in 0..samples {
        for i in 0..needed {
            let j = i + below(deck.len() - i);
            deck.swap(i, j);
        }
        let mut cards = [0; 7];
        cards[2..2 + board.len()].copy_from_slice(board);
        cards[2 + board.len()..].copy_from_slice(&deck[..missing]);
        cards[..2].copy_from_slice(&hole);
        let own = rank_cards(&cards);
        let (mut beaten, mut ties) = (false, 1.0);
        for other in deck[missing..needed].as_chunks::<2>().0 {
            cards[..2].copy_from_slice(other);
            let score = rank_cards(&cards);
            beaten |= score > own;
            ties += f64::from(u8::from(score == own));
        }
        if !beaten {
            won += 1.0 / ties;
        }
    }
    won / f64::from(samples.max(1))
}

struct Tally<'a> {
    hands: &'a [[u8; 2]],
    /// Two places for a hand, then the board.
    cards: [u8; 7],
    won: Vec<f64>,
    boards: u32,
}

impl<'a> Tally<'a> {
    fn new(hands: &'a [[u8; 2]], cards: [u8; 7]) -> Self {
        Self {
            hands,
            cards,
            won: vec![0.0; hands.len()],
            boards: 0,
        }
    }

    fn deal(&mut self, deck: &[u8], missing: usize) {
        if missing == 0 {
            return self.score();
        }
        for (i, &card) in deck.iter().enumerate() {
            self.cards[7 - missing] = card;
            self.deal(&deck[i + 1..], missing - 1);
        }
    }

    fn score(&mut self) {
        let (mut best, mut winners, mut ties) = (0, 0u16, 0u32);
        for (i, hand) in self.hands.iter().enumerate() {
            self.cards[..2].copy_from_slice(hand);
            let score = rank_cards(&self.cards);
            if score > best || ties == 0 {
                (best, winners, ties) = (score, 0, 0);
            }
            if score == best {
                winners |= 1 << i;
                ties += 1;
            }
        }
        let share = 1.0 / f64::from(ties.max(1));
        for (i, won) in self.won.iter_mut().enumerate() {
            if winners & 1 << i != 0 {
                *won += share;
            }
        }
        self.boards += 1;
    }

    fn add(mut self, other: Self) -> Self {
        for (won, more) in self.won.iter_mut().zip(other.won) {
            *won += more;
        }
        self.boards += other.boards;
        self
    }

    fn shares(self) -> Vec<f64> {
        let boards = f64::from(self.boards.max(1));
        self.won.into_iter().map(|won| won / boards).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn card(rank: u8, suit: u8) -> u8 {
        suit * 13 + rank
    }

    #[test]
    fn known_matchups_have_their_published_equity() {
        // Aces of spades and hearts against kings of the other two suits.
        let aces = [card(12, 3), card(12, 2)];
        let kings = [card(11, 0), card(11, 1)];
        let flop = [card(0, 0), card(5, 1), card(9, 2)];
        let shares = equities(&[aces, kings], &flop, &[]);
        // Two kings in 45 unseen cards over two streets: 1 - 43*42/(45*44).
        let runner = 1.0 - (43.0 * 42.0) / (45.0 * 44.0);
        assert!((shares[1] - runner).abs() < 0.01, "{shares:?}");
        assert!((shares.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        // A dead king halves the outs of the turn-to-river draw.
        let turn = [flop[0], flop[1], flop[2], card(6, 3)];
        let live = equities(&[aces, kings], &turn, &[]);
        let dead = equities(&[aces, kings], &turn, &[card(11, 2)]);
        assert!((live[1] - 2.0 / 44.0).abs() < 1e-9, "{live:?}");
        assert!((dead[1] - 1.0 / 43.0).abs() < 1e-9, "{dead:?}");
    }

    #[test]
    fn a_hand_against_random_ones_has_its_known_equity() {
        let aces = [card(12, 0), card(12, 1)];
        let share = against_random(aces, &[], 1, 20_000);
        assert!((share - 0.85).abs() < 0.02, "{share}");
        let royal = [card(8, 0), card(9, 0), card(10, 0)];
        assert_eq!(
            against_random([card(11, 0), card(12, 0)], &royal, 8, 50),
            1.0
        );
    }

    #[test]
    fn a_complete_board_decides_and_a_tie_splits() {
        let board = [
            card(8, 0),
            card(9, 1),
            card(10, 2),
            card(11, 3),
            card(12, 0),
        ];
        let shares = equities(&[[0, 1], [15, 16], [30, 31]], &board, &[]);
        assert!(shares.iter().all(|s| (s - 1.0 / 3.0).abs() < 1e-9));
    }
}

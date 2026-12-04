//! The only source of randomness in the poker domain.
//!
//! Everything draws from the operating system through `getrandom`, so decks,
//! seat draws and shuffles are unpredictable. Entropy failure is treated as
//! fatal (panic): dealing from a predictable deck would silently compromise
//! every hand, which is worse than refusing to run. Tests script hands through
//! `#[cfg(test)]` constructors instead of seeding this module.

fn random_u64() -> u64 {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes).expect("operating system entropy source unavailable");
    u64::from_le_bytes(bytes)
}

/// Uniform integer in `0..n`, free of modulo bias.
///
/// # Panics
/// Panics if `n == 0` or if the OS entropy source fails.
pub fn below(n: usize) -> usize {
    assert!(n > 0, "below(0) has no valid result");
    let n = n as u64;
    // Reject the top `2^64 mod n` values so every residue is equally likely.
    let rejected = (u64::MAX % n + 1) % n;
    loop {
        let sample = random_u64();
        if sample <= u64::MAX - rejected {
            return (sample % n) as usize;
        }
    }
}

/// Fisher-Yates shuffle; every permutation is equally likely.
pub fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        items.swap(i, below(i + 1));
    }
}

/// A freshly shuffled 52-card deck (`0..52`).
pub fn shuffled_deck() -> [u8; 52] {
    let mut deck = std::array::from_fn(|card| card as u8);
    shuffle(&mut deck);
    deck
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_stays_in_range_and_covers_it() {
        let mut seen = [0_u32; 7];
        for _ in 0..7_000 {
            seen[below(7)] += 1;
        }
        // Expected 1000 each; a fair source is nowhere near these bounds.
        assert!(seen.iter().all(|&count| (700..1300).contains(&count)));
        assert_eq!(below(1), 0);
    }

    #[test]
    #[should_panic(expected = "below(0)")]
    fn below_zero_panics() {
        below(0);
    }

    #[test]
    fn shuffle_permutes_and_handles_tiny_slices() {
        let mut empty: [u8; 0] = [];
        shuffle(&mut empty);
        let mut one = [9];
        shuffle(&mut one);
        assert_eq!(one, [9]);

        let mut deck = shuffled_deck();
        assert_ne!(deck, std::array::from_fn::<u8, 52, _>(|i| i as u8));
        deck.sort_unstable();
        assert!(deck.iter().enumerate().all(|(i, &c)| usize::from(c) == i));
    }

    #[test]
    fn shuffle_is_roughly_uniform_over_positions() {
        let mut first = [0_u32; 4];
        for _ in 0..4_000 {
            let mut items = [0_usize, 1, 2, 3];
            shuffle(&mut items);
            first[items[0]] += 1;
        }
        assert!(first.iter().all(|&count| (800..1200).contains(&count)));
    }
}

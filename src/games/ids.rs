//! Stable, URL-safe ids of the lobby's cash games (`[a-z0-9-]+`).
//!
//! A *game* groups every table with the same asset, stakes and size (see
//! [`super::GameInfo`]). Its id is derived, never stored:
//!
//! * a lobby preset's id is its name slugified (`PLAY 5/10` is `play-5-10`);
//!   configuration validation rejects presets whose ids collide, or that look
//!   like the id of a user-created game;
//! * the id of the games of user-created tables spells out the whole game:
//!   `{asset}-{small_blind}-{big_blind}-{seats}max-{min_buy_in}-{max_buy_in}`,
//!   e.g. `usdc-base-1-2-6max-40-200`. Read from the right it parses without
//!   ambiguity, so two different games never share an id.
//!
//! A preset id can never equal a user game id because validation refuses
//! preset ids ending in the five-number shape of the latter (see
//! [`is_table_game_id`]).

use crate::poker::cash::CashConfig;

/// Lowercases `name` and turns every run of characters that are not ASCII
/// letters or digits into one hyphen, trimming hyphens at both ends. The
/// result is empty when `name` has no ASCII letter or digit.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(out.trim_end_matches('-').len());
    out
}

/// The id of the game of user-created tables with these stakes.
pub fn table_game_id(asset: &str, config: &CashConfig) -> String {
    format!(
        "{asset}-{}-{}-{}max-{}-{}",
        config.small_blind, config.big_blind, config.seats, config.min_buy_in, config.max_buy_in
    )
}

/// The id of the game a cash table belongs to: its lobby preset's slug, or
/// [`table_game_id`] for a table a user opened.
pub fn game_id(lobby: Option<&str>, asset: &str, config: &CashConfig) -> String {
    match lobby {
        Some(preset) => slug(preset),
        None => table_game_id(asset, config),
    }
}

/// Whether `id` has the shape of a [`table_game_id`]: it ends in
/// `-{n}-{n}-{n}max-{n}-{n}` after a non-empty prefix.
pub fn is_table_game_id(id: &str) -> bool {
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = id.split('-').collect();
    let Some(n) = parts.len().checked_sub(5).filter(|&n| n >= 1) else {
        return false;
    };
    let tail = &parts[n..];
    numeric(tail[0])
        && numeric(tail[1])
        && tail[2].strip_suffix("max").is_some_and(numeric)
        && numeric(tail[3])
        && numeric(tail[4])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poker::engine::Rake;

    fn config() -> CashConfig {
        CashConfig {
            seats: 6,
            small_blind: 1,
            big_blind: 2,
            min_buy_in: 40,
            max_buy_in: 200,
            rake: Rake::NONE,
        }
    }

    #[test]
    fn slugs_are_lowercase_alphanumerics_joined_by_single_hyphens() {
        assert_eq!(slug("PLAY 5/10"), "play-5-10");
        assert_eq!(slug("  ETH  1/2 -- High Stakes! "), "eth-1-2-high-stakes");
        assert_eq!(slug("Ünï 5"), "n-5", "non-ASCII letters separate words");
        assert_eq!(slug("!!!"), "");
        assert_eq!(slug(""), "");
    }

    #[test]
    fn user_game_ids_spell_out_the_game_and_are_recognised() {
        let id = table_game_id("usdc-base", &config());
        assert_eq!(id, "usdc-base-1-2-6max-40-200");
        assert!(is_table_game_id(&id));
        assert!(is_table_game_id("play-1-2-6max-40-200"));
        for not in [
            "play-5-10",
            "1-2-6max-40-200",
            "x-1-2-6-40-200",
            "x-1-2-max-40-200",
            "x-1-2-6max-40",
            "",
        ] {
            assert!(!is_table_game_id(not), "{not}");
        }
    }
}

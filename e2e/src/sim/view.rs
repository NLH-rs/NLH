//! Tolerant parsers for table / tournament views, plus legal-action selection.
#![allow(dead_code)] // parsed-but-unused view fields document the wire format
//! Wire shapes: `TableDetail`/`TournamentTableDetail` (revision + nested `table`), `TournamentDetail`
//! (nested `tournament`); see src/games/model.rs and src/poker. Missing fields parse to defaults.
use super::util::{str_at, u64_at};
use rand::{Rng, RngExt};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default)]
pub struct Legal {
    pub can_fold: bool,
    pub can_check: bool,
    pub can_call: bool,
    pub to_call: u64,
    pub min_raise_to: Option<u64>,
    pub max_raise_to: Option<u64>,
    pub all_in_to: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct TableInfo {
    pub revision: u64,
    pub turn_deadline: Option<u64>,
    pub my_seat: Option<usize>,
    pub actor: Option<usize>,
    pub legal: Option<Legal>,
    pub hand_live: bool,
    pub hand_number: u64,
    /// My total chips at the table (cash views).
    pub stack: Option<u64>,
    pub leaving: bool,
    pub missed_turns: u64,
    pub in_hand: bool,
    pub seated_players: usize,
    pub big_blind: Option<u64>,
    /// Other players' hole cards visible before any showdown (must always be 0).
    pub leaked_hole_cards: usize,
}

fn legal_of(v: &Value) -> Option<Legal> {
    if !v.is_object() {
        return None;
    }
    let b = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    Some(Legal {
        can_fold: b("can_fold"),
        can_check: b("can_check"),
        can_call: b("can_call"),
        to_call: u64_at(v, &["to_call"]).unwrap_or(0),
        min_raise_to: u64_at(v, &["min_raise_to"]),
        max_raise_to: u64_at(v, &["max_raise_to"]),
        all_in_to: u64_at(v, &["all_in_to"]),
    })
}

/// Parses a cash-table view (`CashView` + `revision`) or a tournament table view of the same shape.
pub fn parse_table(v: &Value) -> TableInfo {
    // Wire shape: `{id, revision, names, table: {config, seats, you, hand, ..}}`; `revision` is top-level.
    let revision = u64_at(v, &["revision"]).unwrap_or(0);
    let turn_deadline = u64_at(v, &["turn_deadline"]);
    let v = v.get("table").filter(|t| t.is_object()).unwrap_or(v);
    let hand = v.get("hand").filter(|h| h.is_object());
    let my_seat = v.get("you").and_then(Value::as_u64).map(|s| s as usize);
    let seats = v.get("seats").and_then(Value::as_array);
    let mine = my_seat
        .and_then(|s| seats.and_then(|a| a.get(s)))
        .filter(|x| x.is_object());
    TableInfo {
        revision,
        turn_deadline,
        my_seat,
        actor: hand
            .and_then(|h| h.get("actor"))
            .and_then(Value::as_u64)
            .map(|a| a as usize),
        legal: hand.and_then(|h| h.get("legal")).and_then(legal_of),
        hand_live: v.get("hand_live").and_then(Value::as_bool).unwrap_or(false),
        hand_number: u64_at(v, &["hand_number"]).unwrap_or(0),
        stack: mine.and_then(|m| u64_at(m, &["stack"])),
        leaving: mine.is_some_and(|m| {
            m.get("leaving")
                .is_some_and(|l| !l.is_null() && l != &Value::Bool(false))
        }),
        missed_turns: mine.and_then(|m| u64_at(m, &["missed_turns"])).unwrap_or(0),
        in_hand: mine
            .and_then(|m| m.get("in_hand"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        seated_players: seats.map_or(0, |a| a.iter().filter(|s| s.is_object()).count()),
        // A player who has just left still sees the pair they were dealt, so only seated viewers are checked.
        leaked_hole_cards: if my_seat.is_some() {
            hidden_cards_visible(hand, true)
        } else {
            0
        },
        big_blind: hand
            .and_then(|h| u64_at(h, &["big_blind"]))
            .or_else(|| v.get("config").and_then(|c| u64_at(c, &["big_blind"]))),
    }
}

/// Hole cards visible without a showdown beyond what the viewer may see: spectators (`seated` =
/// false and no token) see none; a seated viewer sees at most their own pair. (A player who left and
/// re-sat mid-hand still sees their own pair under the old seat index, hence "more than one".)
pub fn hidden_cards_visible(hand: Option<&Value>, seated: bool) -> usize {
    let Some(h) = hand.filter(|h| !h["showdown"].as_bool().unwrap_or(false)) else {
        return 0;
    };
    let visible = h.get("players").and_then(Value::as_array).map_or(0, |ps| {
        ps.iter().filter(|p| !p["hole_cards"].is_null()).count()
    });
    visible.saturating_sub(usize::from(seated))
}

impl TableInfo {
    pub fn my_turn(&self) -> bool {
        self.my_seat.is_some()
            && self.actor.is_some()
            && self.actor == self.my_seat
            && self.legal.is_some()
    }
}

#[derive(Clone, Debug, Default)]
pub struct TournamentInfo {
    pub phase: String,
    pub viewer_table: Option<u64>,
    pub players: usize,
    pub max_entrants: u64,
    pub entry_fee: Option<u64>,
    pub prize_pool: Option<u64>,
    pub prizes: Vec<u64>,
    pub places: Vec<u64>,
}

/// Parses `GET /v1/tournaments/{id}` (`{id, .., tournament: TournamentView}`) or a list item
/// (flattened summary, `entrants` is a count there).
pub fn parse_tournament(v: &Value) -> TournamentInfo {
    let t = v.get("tournament").filter(|t| t.is_object()).unwrap_or(v);
    let standings = t
        .get("standings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let cfg = t.get("config").filter(|c| c.is_object()).unwrap_or(t);
    TournamentInfo {
        phase: str_at(t, &["phase"]).unwrap_or("").to_string(),
        viewer_table: u64_at(t, &["your_table"]),
        players: match t.get("entrants") {
            Some(Value::Array(a)) => a.len(),
            Some(n) => n.as_u64().unwrap_or(0) as usize,
            None => 0,
        },
        max_entrants: u64_at(cfg, &["max_entrants"]).unwrap_or(0),
        entry_fee: u64_at(cfg, &["entry_fee"]),
        prize_pool: u64_at(t, &["prize_pool"]),
        prizes: standings
            .iter()
            .filter_map(|s| u64_at(s, &["prize"]))
            .collect(),
        places: standings
            .iter()
            .filter_map(|s| u64_at(s, &["place"]))
            .collect(),
    }
}

/// Picks a random LEGAL action. Returns the wire JSON and a short label.
pub fn choose_action(l: &Legal, rng: &mut impl Rng) -> (Value, &'static str) {
    let raise_range = match (l.min_raise_to, l.max_raise_to) {
        (Some(a), Some(b)) if a <= b => Some((a, b)),
        _ => None,
    };
    let mut options: Vec<(u32, &'static str)> = Vec::new();
    if l.can_check {
        options.push((50, "check"));
        if l.can_fold {
            options.push((3, "fold"));
        }
    } else {
        if l.can_call {
            options.push((50, "call"));
        }
        if l.can_fold {
            options.push((30, "fold"));
        }
    }
    if raise_range.is_some() {
        options.push((18, "raise"));
    }
    if l.all_in_to.is_some() {
        options.push((5, "all_in"));
    }
    if options.is_empty() {
        // Defensive: nothing advertised; fold is always the safest guess.
        return (json!({"type": "fold"}), "fold");
    }
    let total: u32 = options.iter().map(|o| o.0).sum();
    let mut roll = rng.random_range(0..total);
    let mut pick = options[0].1;
    for (w, name) in &options {
        if roll < *w {
            pick = name;
            break;
        }
        roll -= w;
    }
    match pick {
        "check" => (json!({"type": "check"}), "check"),
        "call" => (json!({"type": "call"}), "call"),
        "fold" => (json!({"type": "fold"}), "fold"),
        "all_in" => (json!({"type": "all_in"}), "all_in"),
        _ => {
            let (lo, hi) = raise_range.unwrap();
            // Mostly small raises, sometimes pot-sized or max.
            let to = match rng.random_range(0..10) {
                0 => hi,
                1..=6 => lo,
                _ => rng.random_range(lo..=hi),
            };
            (json!({"type": "raise", "to": to}), "raise")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;

    #[test]
    fn chosen_actions_are_legal() {
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(1);
        let cases = [
            Legal {
                can_fold: true,
                can_check: true,
                can_call: false,
                to_call: 0,
                min_raise_to: Some(4),
                max_raise_to: Some(100),
                all_in_to: Some(100),
            },
            Legal {
                can_fold: true,
                can_check: false,
                can_call: true,
                to_call: 6,
                min_raise_to: None,
                max_raise_to: None,
                all_in_to: Some(6),
            },
            Legal {
                can_fold: true,
                can_check: false,
                can_call: true,
                to_call: 6,
                min_raise_to: Some(12),
                max_raise_to: Some(12),
                all_in_to: None,
            },
        ];
        for l in &cases {
            for _ in 0..500 {
                let (a, name) = choose_action(l, &mut rng);
                match name {
                    "check" => assert!(l.can_check),
                    "call" => assert!(l.can_call),
                    "fold" => assert!(l.can_fold),
                    "all_in" => assert!(l.all_in_to.is_some()),
                    "raise" => {
                        let to = a["to"].as_u64().unwrap();
                        assert!(to >= l.min_raise_to.unwrap() && to <= l.max_raise_to.unwrap());
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    #[test]
    fn parses_cash_view() {
        let v = json!({"revision": 7, "table": {"you": 1, "hand_live": true, "hand_number": 3,
            "seats": [null, {"player":"x","stack":120,"missed_turns":1,"leaving":false,"in_hand":true}],
            "hand": {"actor": 1, "big_blind": 2, "legal": {"can_fold": true, "can_check": false, "can_call": true, "to_call": 2, "min_raise_to": 4, "max_raise_to": 120, "all_in_to": 120}}}});
        let t = parse_table(&v);
        assert!(t.my_turn());
        assert_eq!(
            (t.revision, t.stack, t.missed_turns, t.seated_players),
            (7, Some(120), 1, 1)
        );
    }

    #[test]
    fn parses_tournament_detail_and_list_item() {
        let detail = json!({"id": "t", "revision": 3, "tournament": {
            "phase": "finished", "config": {"entry_fee": 50, "max_entrants": 4},
            "entrants": [{"player": "a"}, {"player": "b"}], "your_table": 2, "prize_pool": 100,
            "standings": [{"player": "a", "place": 1, "prize": 65}, {"player": "b", "place": 2, "prize": 35}]}});
        let t = parse_tournament(&detail);
        assert_eq!(
            (
                t.phase.as_str(),
                t.players,
                t.entry_fee,
                t.prize_pool,
                t.viewer_table
            ),
            ("finished", 2, Some(50), Some(100), Some(2))
        );
        assert_eq!((t.prizes, t.places), (vec![65, 35], vec![1, 2]));
        let item = json!({"id": "t", "phase": "registering", "entrants": 3, "max_entrants": 18, "entry_fee": 100});
        let t = parse_tournament(&item);
        assert_eq!(
            (t.phase.as_str(), t.players, t.max_entrants),
            ("registering", 3, 18)
        );
    }

    #[test]
    fn foreign_hole_cards_are_detected() {
        let hand = |showdown: bool| json!({"showdown": showdown, "players": [{"seat": 0, "hole_cards": [1, 2]}, {"seat": 1, "hole_cards": null}, {"seat": 2, "hole_cards": [3, 4]}]});
        assert_eq!(hidden_cards_visible(Some(&hand(false)), true), 1);
        assert_eq!(hidden_cards_visible(Some(&hand(false)), false), 2);
        assert_eq!(hidden_cards_visible(Some(&hand(true)), true), 0);
        assert_eq!(hidden_cards_visible(None, true), 0);
    }
}

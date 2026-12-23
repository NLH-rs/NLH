//! Hand history: what is stored of every finished hand, and what each viewer
//! may see of it.
//!
//! # What is stored
//! [`StoredHand`] is the JSON document kept per hand (see
//! `crate::store::Tx::insert_hand`): who sat where, every seat's starting
//! stack and **hole cards**, the ordered action log, the board by street, the
//! pots with their winners, the rake and who showed at showdown. The undealt
//! deck and the shuffle are never part of it: the engine's
//! [`HandRecord`] has no field for them.
//!
//! # What a viewer sees (the reveal policy)
//! Stored hole cards are only shown when [`Viewer`] qualifies, computed at
//! request time so the policy can change without touching stored data:
//!
//! * the viewer was dealt that seat;
//! * the seat's cards were tabled at showdown (they were public at the table);
//! * the hand is fully public: `now >= reveal_at`, where `reveal_at` is
//!   `ended_at + reveal_after_secs` for a cash hand and the tournament's
//!   finish time plus `reveal_after_secs` for a tournament hand (unknown while
//!   the tournament runs), and `[history] reveal_hole_cards` is on.
//!
//! The delay exists because folded and mucked cards are strategy information:
//! showing them while the table still plays would let a colluding player at
//! another seat, or a bot reading the public feed, see what opponents folded.
//! Tournaments reveal only after they finish, since a tournament's later hands
//! depend on its earlier ones for hours. See "Hand history and replays" in
//! `docs/guide/games.md`.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    config::HistoryConfig,
    poker::{
        CompletedHand,
        engine::{HandCategory, HandRecord, LoggedKind, RecordedSeat, Street},
    },
    store::{HandPlayer, HandRow},
};

/// Where a finished hand was played.
#[derive(Clone, Copy, Debug)]
pub struct HandOrigin<'a> {
    /// Cash table id; `None` for tournament hands.
    pub table: Option<Uuid>,
    /// Tournament id; `None` for cash hands.
    pub tournament: Option<Uuid>,
    /// Asset id of the chips.
    pub asset: &'a str,
}

/// One player of a stored hand.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct StoredPlayer {
    /// At least one accepted agent decision and no owner decisions.
    #[serde(default)]
    pub agent_only: bool,
    /// Private index input; never stored in the history document or sent to a viewer.
    #[serde(skip)]
    pub(crate) agent_key: Option<Uuid>,
    /// Seat index.
    pub seat: usize,
    /// Account id.
    pub player: Uuid,
    /// Display name when the hand was played.
    pub name: String,
}

/// A finished hand as persisted (the `detail` JSON of the `hands` table).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct StoredHand {
    /// Hand id.
    pub id: Uuid,
    /// Cash table id; `None` for tournament hands.
    pub table: Option<Uuid>,
    /// Tournament id; `None` for cash hands.
    pub tournament: Option<Uuid>,
    /// Tournament table number.
    pub table_number: Option<u32>,
    /// Hand number at its table.
    pub hand_number: u64,
    /// Asset id.
    pub asset: String,
    /// When the hand was dealt (Unix ms).
    pub started_at: u64,
    /// When the hand ended (Unix ms).
    pub ended_at: u64,
    /// Everyone dealt in, by seat.
    pub players: Vec<StoredPlayer>,
    /// Cards, actions, pots.
    pub record: HandRecord,
}

impl StoredHand {
    /// Builds the stored form of a hand a table just finished. `names` maps
    /// players to the names they play under; a player missing from it (which
    /// the runtime avoids) is stored with an empty name.
    pub fn new(
        origin: HandOrigin<'_>,
        hand: CompletedHand,
        names: &BTreeMap<Uuid, String>,
    ) -> Self {
        let players = hand
            .players
            .iter()
            .enumerate()
            .filter_map(|(seat, player)| {
                let player = (*player)?;
                Some(StoredPlayer {
                    agent_only: false,
                    agent_key: None,
                    seat,
                    player,
                    name: names.get(&player).cloned().unwrap_or_default(),
                })
            })
            .collect();
        Self {
            id: hand.id,
            table: origin.table,
            tournament: origin.tournament,
            table_number: hand.table,
            hand_number: hand.number,
            asset: origin.asset.to_owned(),
            started_at: hand.started_at,
            ended_at: hand.ended_at,
            players,
            record: hand.record,
        }
    }

    pub(crate) fn take_decisions(
        &mut self,
        decisions: &mut BTreeMap<Uuid, bool>,
        keys: &mut BTreeMap<Uuid, Uuid>,
    ) {
        for p in &mut self.players {
            p.agent_only = decisions.remove(&p.player).unwrap_or_default();
            p.agent_key = keys.remove(&p.player);
        }
    }

    /// The row the store keeps for this hand.
    pub fn to_row(&self) -> Result<HandRow, serde_json::Error> {
        Ok(HandRow {
            id: self.id.to_string(),
            game: self.table.map(|t| t.to_string()),
            tournament: self.tournament.map(|t| t.to_string()),
            table_number: self.table_number,
            hand_number: self.hand_number,
            asset: self.asset.clone(),
            started_at: self.started_at,
            ended_at: self.ended_at,
            players: self
                .players
                .iter()
                .map(|p| {
                    let mut facts =
                        HandPlayer::from_record(p.player.to_string(), p.seat, &self.record);
                    facts.agent_only = p.agent_only;
                    facts.agent_key = p.agent_key;
                    facts
                })
                .collect(),
            detail: serde_json::to_string(self)?,
        })
    }

    fn player_at(&self, seat: usize) -> Option<&StoredPlayer> {
        self.players.iter().find(|p| p.seat == seat)
    }

    /// Chips contested: the awarded pots plus the rake.
    fn pot(&self) -> u64 {
        self.record
            .pots
            .iter()
            .map(|p| p.amount)
            .sum::<u64>()
            .saturating_add(self.record.rake)
    }
}

/// Who is asking, and when.
#[derive(Clone, Copy, Debug)]
pub struct Viewer {
    /// The signed-in account, if any.
    pub player: Option<Uuid>,
    /// The time of the request (Unix ms).
    pub now: u64,
}

/// The reveal policy of `[history]`.
#[derive(Clone, Copy, Debug)]
pub struct RevealPolicy {
    after_ms: u64,
    hole_cards: bool,
}

impl RevealPolicy {
    /// The policy of the configuration.
    pub fn new(cfg: &HistoryConfig) -> Self {
        Self {
            after_ms: cfg.reveal_after_secs.saturating_mul(1000),
            hole_cards: cfg.reveal_hole_cards,
        }
    }

    /// When every hole card of `hand` becomes public (Unix ms); `None` if that
    /// never happens (reveal is off) or is not known yet (the tournament still
    /// runs). `finished_at` is the tournament's finish time.
    pub fn reveal_at(&self, hand: &StoredHand, finished_at: Option<u64>) -> Option<u64> {
        if !self.hole_cards {
            return None;
        }
        let base = match hand.tournament {
            Some(_) => finished_at?,
            None => hand.ended_at,
        };
        Some(base.saturating_add(self.after_ms))
    }
}

/// A winner line of a [`HandSummary`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SummaryWinner {
    /// Account id.
    pub player: Uuid,
    /// Display name when the hand was played.
    pub name: String,
    /// Chips won over all pots.
    pub amount: u64,
}

/// A player line of a [`HandSummary`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SummaryPlayer {
    /// Account id.
    pub player: Uuid,
    /// Display name when the hand was played.
    pub name: String,
    /// Seat index.
    pub seat: usize,
}

/// One hand in a list: public facts only, no hole cards.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HandSummary {
    /// Hand id.
    pub id: Uuid,
    /// Cash table id; `null` for tournament hands.
    pub table: Option<Uuid>,
    /// Tournament id; `null` for cash hands.
    pub tournament: Option<Uuid>,
    /// Tournament table number; `null` for cash hands.
    pub table_number: Option<u32>,
    /// Hand number at its table.
    pub hand_number: u64,
    /// Asset id.
    pub asset: String,
    /// Small blind.
    pub small_blind: u64,
    /// Big blind.
    pub big_blind: u64,
    /// Ante per player (0: the engine plays without antes).
    pub ante: u64,
    /// When the hand was dealt (Unix ms).
    pub started_at: u64,
    /// When the hand ended (Unix ms).
    pub ended_at: u64,
    /// Everyone dealt in.
    pub players: Vec<SummaryPlayer>,
    /// Chips contested: the awarded pots plus the rake.
    pub pot: u64,
    /// The community cards dealt.
    pub board: Vec<u8>,
    /// Who won chips, best first.
    pub winners: Vec<SummaryWinner>,
}

impl HandSummary {
    /// The summary of `hand`.
    pub fn of(hand: &StoredHand) -> Self {
        let mut won: BTreeMap<usize, u64> = BTreeMap::new();
        for winner in hand.record.pots.iter().flat_map(|pot| &pot.winners) {
            *won.entry(winner.seat).or_default() += winner.amount;
        }
        let mut winners: Vec<SummaryWinner> = won
            .into_iter()
            .filter(|&(_, amount)| amount > 0)
            .filter_map(|(seat, amount)| {
                let p = hand.player_at(seat)?;
                Some(SummaryWinner {
                    player: p.player,
                    name: p.name.clone(),
                    amount,
                })
            })
            .collect();
        winners.sort_by(|a, b| b.amount.cmp(&a.amount).then(a.player.cmp(&b.player)));
        Self {
            id: hand.id,
            table: hand.table,
            tournament: hand.tournament,
            table_number: hand.table_number,
            hand_number: hand.hand_number,
            asset: hand.asset.clone(),
            small_blind: hand.record.small_blind,
            big_blind: hand.record.big_blind,
            ante: hand.record.ante,
            started_at: hand.started_at,
            ended_at: hand.ended_at,
            players: hand
                .players
                .iter()
                .map(|p| SummaryPlayer {
                    player: p.player,
                    name: p.name.clone(),
                    seat: p.seat,
                })
                .collect(),
            pot: hand.pot(),
            board: hand.record.board.clone(),
            winners,
        }
    }
}

/// A seat of a [`HandDetail`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DetailSeat {
    /// Seat index.
    pub seat: usize,
    /// Account id.
    pub player: Uuid,
    /// Display name when the hand was played.
    pub name: String,
    /// A published model alias whose owner opted into connecting it to this account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_alias: Option<String>,
    /// The seat made at least one accepted agent decision and no owner decisions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_only: bool,
    /// Chips behind when the hand was dealt.
    pub stack: u64,
    /// The two hole cards, or `null` if this viewer may not see them yet.
    pub cards: Option<[u8; 2]>,
    /// The cards were tabled at showdown.
    pub shown: bool,
    /// Category of the seat's best hand; only for a seat that showed at
    /// showdown (whatever the viewer may see of its hole cards).
    pub hand: Option<HandCategory>,
    /// The five cards of that hand, most significant first; only with `hand`.
    pub best: Option<[u8; 5]>,
}

/// One entry of the action log of a [`HandDetail`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DetailAction {
    /// Street the action was taken on.
    pub street: Street,
    /// Acting seat.
    pub seat: usize,
    /// Account id of the acting seat.
    pub player: Uuid,
    /// What was done.
    #[serde(rename = "type")]
    pub kind: LoggedKind,
    /// Chips this action moved into the pot.
    pub amount: u64,
    /// The seat's total wager on the street after the action.
    pub to: u64,
    /// Chips in the pot after the action.
    pub pot: u64,
    /// When it happened (Unix ms).
    pub at: u64,
    /// Whether this check or fold was applied after the turn clock expired.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
}

/// The board cards by street; a street not reached is `null`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Streets {
    /// The three flop cards.
    pub flop: Option<Vec<u8>>,
    /// The turn card.
    pub turn: Option<Vec<u8>>,
    /// The river card.
    pub river: Option<Vec<u8>>,
}

/// A winner of a pot of a [`HandDetail`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DetailWinner {
    /// Winning seat.
    pub seat: usize,
    /// Account id.
    pub player: Uuid,
    /// Chips won from this pot.
    pub amount: u64,
    /// Category of the winning hand (`pair`, `flush`, ...); only when the hand
    /// was shown at showdown.
    pub hand: Option<HandCategory>,
    /// The five cards of the winning hand, most significant first; only when
    /// the hand was shown at showdown (and for hands stored since the field
    /// exists).
    pub best: Option<[u8; 5]>,
}

/// One awarded pot of a [`HandDetail`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DetailPot {
    /// Chips awarded, after the rake.
    pub amount: u64,
    /// Its winners.
    pub winners: Vec<DetailWinner>,
}

/// How much of the hole cards a [`HandDetail`] reveals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reveal {
    /// Own and tabled cards only.
    Partial,
    /// Every dealt-in seat's cards.
    All,
}

/// A hand in full, as one viewer may see it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HandDetail {
    /// Everything of the summary.
    #[serde(flatten)]
    pub summary: HandSummary,
    /// Public room branding for offline replay artwork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<HandRoom>,
    /// Seat holding the dealer button.
    pub button: usize,
    /// Dealt-in seats.
    pub seats: Vec<DetailSeat>,
    /// Blind posts and actions in order.
    pub actions: Vec<DetailAction>,
    /// The board by street.
    pub streets: Streets,
    /// Awarded pots, main pot first.
    pub pots: Vec<DetailPot>,
    /// Chips the house took.
    pub rake: u64,
    /// `all` once every hole card is public.
    pub reveal: Reveal,
    /// When every hole card becomes public (Unix ms); `null` while the
    /// tournament runs, or always when `[history] reveal_hole_cards` is off.
    pub reveal_at: Option<u64>,
}

/// Public room identity, without routing details or credentials.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HandRoom {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
}

impl HandDetail {
    /// Chips `player` won or lost in this hand; `None` if not dealt in.
    pub(crate) fn net(&self, player: Uuid) -> Option<i128> {
        let seat = self.seats.iter().find(|s| s.player == player)?.seat;
        let put = |seat: usize| -> i128 {
            let own = self.actions.iter().filter(|a| a.seat == seat);
            own.map(|a| i128::from(a.amount)).sum()
        };
        let won: i128 = self
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .filter(|winner| winner.seat == seat)
            .map(|winner| i128::from(winner.amount))
            .sum();
        // Chips nobody matched went back to the seat that put in the most.
        let wagered: i128 = self.actions.iter().map(|a| i128::from(a.amount)).sum();
        let returned = wagered - i128::from(self.summary.pot);
        let returned = if returned > 0
            && self
                .seats
                .iter()
                .all(|other| other.seat == seat || put(other.seat) < put(seat))
        {
            returned
        } else {
            0
        };
        Some(won + returned - put(seat))
    }

    /// Check the structural assumptions of offline replay for user-edited
    /// documents. This neither verifies results nor grants access to any cards.
    pub(crate) fn validate_for_replay(&self) -> Result<(), &'static str> {
        use crate::poker::MAX_SEATS;

        if !(2..=MAX_SEATS).contains(&self.seats.len()) || self.button >= MAX_SEATS {
            return Err("invalid seat count or dealer button");
        }
        let mut players = [None; MAX_SEATS];
        let mut seen_cards = [false; 52];
        let mut add_card = |card: u8| {
            let used = seen_cards
                .get_mut(usize::from(card))
                .ok_or("card outside 0..51")?;
            if std::mem::replace(used, true) {
                return Err("duplicate card in the board or hole cards");
            }
            Ok(())
        };
        for seat in &self.seats {
            let player = players.get_mut(seat.seat).ok_or("invalid seat index")?;
            if player.replace(seat.player).is_some() {
                return Err("duplicate seat index");
            }
            if let Some(cards) = seat.cards {
                for card in cards {
                    add_card(card)?;
                }
            }
        }
        let board = self.summary.board.as_slice();
        if !matches!(board.len(), 0 | 3 | 4 | 5)
            || self.streets.flop.as_deref() != board.get(..3)
            || self.streets.turn.as_deref() != board.get(3..4)
            || self.streets.river.as_deref() != board.get(4..5)
        {
            return Err("community cards do not match the streets");
        }
        for &card in board {
            add_card(card)?;
        }

        let matches_player = |seat, player| players.get(seat) == Some(&Some(player));
        for action in &self.actions {
            if !matches_player(action.seat, action.player) {
                return Err("action does not match a dealt-in player");
            }
        }
        if self
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .any(|winner| !matches_player(winner.seat, winner.player))
        {
            return Err("pot winner does not match a dealt-in player");
        }
        Ok(())
    }

    /// The hand as `viewer` may see it under `policy`. `finished_at` is the
    /// finish time of the hand's tournament, if it has finished.
    pub fn of(
        hand: &StoredHand,
        viewer: Viewer,
        policy: RevealPolicy,
        finished_at: Option<u64>,
    ) -> Self {
        let reveal_at = policy.reveal_at(hand, finished_at);
        let public = reveal_at.is_some_and(|at| viewer.now >= at);
        let player_of = |seat: usize| hand.player_at(seat).map(|p| p.player);
        let visible = |seat: &RecordedSeat| {
            public
                || seat.shown
                || (viewer.player.is_some() && viewer.player == player_of(seat.seat))
        };
        let board = &hand.record.board;
        let street = |range: std::ops::Range<usize>| {
            board
                .get(range.clone())
                .map(<[u8]>::to_vec)
                .filter(|cards| cards.len() == range.len())
        };
        Self {
            summary: HandSummary::of(hand),
            room: None,
            button: hand.record.button,
            seats: hand
                .record
                .seats
                .iter()
                .filter_map(|seat| {
                    let p = hand.player_at(seat.seat)?;
                    Some(DetailSeat {
                        seat: seat.seat,
                        player: p.player,
                        name: p.name.clone(),
                        agent_alias: None,
                        agent_only: p.agent_only,
                        stack: seat.stack,
                        cards: visible(seat).then_some(seat.cards),
                        shown: seat.shown,
                        hand: seat.made.map(|m| m.category),
                        best: seat.made.map(|m| m.best),
                    })
                })
                .collect(),
            actions: hand
                .record
                .actions
                .iter()
                .filter_map(|a| {
                    Some(DetailAction {
                        street: a.street,
                        seat: a.seat,
                        player: player_of(a.seat)?,
                        kind: a.kind,
                        amount: a.amount,
                        to: a.to,
                        pot: a.pot,
                        at: a.at,
                        timed_out: a.timed_out,
                    })
                })
                .collect(),
            streets: Streets {
                flop: street(0..3),
                turn: street(3..4),
                river: street(4..5),
            },
            pots: hand
                .record
                .pots
                .iter()
                .map(|pot| DetailPot {
                    amount: pot.amount,
                    winners: pot
                        .winners
                        .iter()
                        .filter_map(|w| {
                            Some(DetailWinner {
                                seat: w.seat,
                                player: player_of(w.seat)?,
                                amount: w.amount,
                                hand: w.hand,
                                best: w.best,
                            })
                        })
                        .collect(),
                })
                .collect(),
            rake: hand.record.rake,
            reveal: if public { Reveal::All } else { Reveal::Partial },
            reveal_at,
        }
    }
}

/// Position in a newest-first hand list: the `(ended_at, id)` of the last hand
/// of the previous page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// `ended_at` of the last hand returned.
    pub ended_at: u64,
    /// Its id.
    pub id: Uuid,
}

impl Cursor {
    /// The cursor behind `hand`.
    pub fn after(hand: &HandSummary) -> Self {
        Self {
            ended_at: hand.ended_at,
            id: hand.id,
        }
    }

    /// The opaque string clients pass as `before`.
    pub fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(format!("{}:{}", self.ended_at, self.id))
    }

    /// Parses what [`Cursor::encode`] produced; `None` for anything else.
    pub fn decode(text: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let (ended_at, id) = text.split_once(':')?;
        Some(Self {
            ended_at: ended_at.parse().ok()?,
            id: id.parse().ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poker::engine::{LoggedAction, PotWinner, RecordedPot};

    const A: Uuid = Uuid::from_u128(1);
    const B: Uuid = Uuid::from_u128(2);

    /// A heads-up hand: A (seat 0) and B (seat 2) see a showdown that A wins,
    /// except that `shown` is chosen by the caller.
    fn hand(tournament: Option<Uuid>, shown: bool) -> StoredHand {
        StoredHand {
            id: Uuid::from_u128(9),
            table: tournament.is_none().then(|| Uuid::from_u128(7)),
            tournament,
            table_number: tournament.map(|_| 3),
            hand_number: 4,
            asset: "play".into(),
            started_at: 1_000,
            ended_at: 2_000,
            players: vec![
                StoredPlayer {
                    agent_only: false,
                    agent_key: None,
                    seat: 0,
                    player: A,
                    name: "ann".into(),
                },
                StoredPlayer {
                    agent_only: false,
                    agent_key: None,
                    seat: 2,
                    player: B,
                    name: "bob".into(),
                },
            ],
            record: HandRecord {
                button: 0,
                small_blind: 1,
                big_blind: 2,
                ante: 0,
                seats: vec![
                    RecordedSeat {
                        seat: 0,
                        stack: 100,
                        cards: [12, 25],
                        shown,
                        made: None,
                    },
                    RecordedSeat {
                        seat: 2,
                        stack: 80,
                        cards: [0, 13],
                        shown,
                        made: None,
                    },
                ],
                actions: vec![LoggedAction {
                    street: Street::Preflop,
                    seat: 0,
                    kind: LoggedKind::SmallBlind,
                    amount: 1,
                    to: 1,
                    pot: 1,
                    at: 1_000,
                    timed_out: false,
                }],
                board: vec![1, 2, 3, 4],
                pots: vec![RecordedPot {
                    amount: 8,
                    winners: vec![PotWinner {
                        seat: 0,
                        amount: 8,
                        hand: None,
                        best: None,
                    }],
                }],
                returns: Vec::new(),
                rake: 1,
                showdown: shown,
            },
        }
    }

    #[test]
    fn fresh_schema_records_profile_and_benchmark_facts_once() {
        use crate::{config::DatabaseConfig, store::Store};
        let dir = tempfile::tempdir().unwrap();
        let cfg = DatabaseConfig {
            path: dir.path().join("stats.sqlite").to_string_lossy().into(),
            busy_timeout_ms: 1000,
        };
        {
            let store = Store::open(&cfg).unwrap();
            store
                .with_tx(|tx| tx.insert_hand(&hand(None, true).to_row().unwrap()))
                .unwrap();
        }
        for _ in 0..2 {
            let store = Store::open(&cfg).unwrap();
            let stats = store
                .with_read(|tx| tx.player_stats(&A.to_string()))
                .unwrap();
            assert_eq!((stats.hands, stats.showdowns, stats.wins), (1, 1, 1));
            let segments = store
                .with_read(|tx| tx.player_segments(&A.to_string()))
                .unwrap();
            assert_eq!(segments.len(), 1);
            assert_eq!(segments[0].1, stats);
            let facts: (f64, bool) = store
                .with_read(|tx| {
                    Ok(tx.conn().query_row(
                        "SELECT net_bb, agent_only FROM hand_players WHERE player = ?",
                        [A.to_string()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?)
                })
                .unwrap();
            assert_eq!(facts, (3.5, false));
        }
    }

    #[test]
    fn profile_counts_only_available_raises_and_flop_bets() {
        use LoggedKind::*;
        use Street::*;
        let mut h = hand(None, false);
        let action = |street, seat, kind, amount, to| LoggedAction {
            street,
            seat,
            kind,
            amount,
            to,
            pot: 0,
            at: 0,
            timed_out: false,
        };
        h.record.actions.extend([
            action(Preflop, 2, BigBlind, 2, 2),
            action(Preflop, 0, Raise, 5, 6),
            action(Preflop, 2, Raise, 16, 18),
            action(Preflop, 0, Fold, 0, 6),
        ]);
        h.record.board.clear();
        h.record.pots[0].winners[0].seat = 2;
        h.record.pots[0].winners[0].amount = 12;
        h.record.returns.push(crate::poker::engine::UncalledReturn {
            street: Preflop,
            seat: 2,
            amount: 12,
        });
        let store = crate::store::fixtures::store();
        let insert = |h: &StoredHand| {
            store
                .with_tx(|tx| tx.insert_hand(&h.to_row().unwrap()))
                .unwrap()
        };
        let stats = |id: Uuid| {
            store
                .with_read(|tx| tx.player_stats(&id.to_string()))
                .unwrap()
        };
        insert(&h);
        assert_eq!(stats(A).ats, (1, 1));
        assert_eq!(stats(A).fold_to_three_bet, (1, 1));
        assert_eq!(stats(B).three_bet, (1, 1));
        assert_eq!(stats(B).net_bb, 3.0);
        assert_eq!(stats(B).wins, 0);

        h.id = Uuid::from_u128(10);
        h.record.actions.pop();
        h.record.returns.clear();
        h.record.board = vec![1, 2, 3];
        h.record.actions.extend([
            action(Preflop, 0, Call, 12, 18),
            action(Flop, 2, Bet, 10, 10),
            action(Flop, 0, Fold, 0, 0),
        ]);
        insert(&h);
        assert_eq!(stats(B).flop_cbet, (1, 1));
        assert_eq!(stats(A).flops, 1);
        assert_eq!(stats(A).fold_to_three_bet, (1, 2));

        h.id = Uuid::from_u128(11);
        h.record.actions.truncate(2);
        h.record.actions.extend([
            action(Preflop, 0, AllIn, 99, 100),
            action(Preflop, 2, Fold, 0, 2),
        ]);
        h.record.board.clear();
        insert(&h);
        assert_eq!(stats(B).three_bet, (2, 2), "cannot raise a heads-up shove");
    }

    fn policy(after_secs: u64, hole_cards: bool) -> RevealPolicy {
        RevealPolicy::new(&HistoryConfig {
            reveal_after_secs: after_secs,
            reveal_hole_cards: hole_cards,
        })
    }

    fn cards(detail: &HandDetail) -> Vec<Option<[u8; 2]>> {
        detail.seats.iter().map(|s| s.cards).collect()
    }

    #[test]
    fn a_replay_exposes_only_the_recorded_controller_status() {
        let mut stored = hand(None, false);
        stored.players[0].agent_only = true;
        stored.players[0].agent_key = Some(Uuid::from_u128(37));
        let view = HandDetail::of(
            &stored,
            Viewer {
                player: None,
                now: 0,
            },
            policy(0, false),
            None,
        );
        let seats = serde_json::to_value(&view.seats).unwrap();
        assert_eq!(seats[0]["agent_only"], true);
        assert!(seats[0].get("agent_key").is_none());
        assert!(seats[0]["cards"].is_null());
        assert!(seats[1].get("agent_only").is_none());
    }

    #[test]
    fn a_stranger_sees_no_folded_cards_until_the_delay_passes() {
        let h = hand(None, false);
        let early = Viewer {
            player: None,
            now: 2_000 + 59_999,
        };
        let late = Viewer {
            player: None,
            now: 2_000 + 60_000,
        };
        let d = HandDetail::of(&h, early, policy(60, true), None);
        assert_eq!(cards(&d), [None, None]);
        assert_eq!((d.reveal, d.reveal_at), (Reveal::Partial, Some(62_000)));
        let d = HandDetail::of(&h, late, policy(60, true), None);
        assert_eq!(cards(&d), [Some([12, 25]), Some([0, 13])]);
        assert_eq!(d.reveal, Reveal::All);
    }

    #[test]
    fn a_player_always_sees_their_own_cards() {
        let h = hand(None, false);
        let now = Viewer {
            player: Some(B),
            now: 2_000,
        };
        let d = HandDetail::of(&h, now, policy(60, true), None);
        assert_eq!(cards(&d), [None, Some([0, 13])]);
        assert_eq!(d.reveal, Reveal::Partial);
    }

    #[test]
    fn cards_tabled_at_showdown_are_public_at_once() {
        let h = hand(None, true);
        let d = HandDetail::of(
            &h,
            Viewer {
                player: None,
                now: 2_000,
            },
            policy(60, true),
            None,
        );
        assert_eq!(cards(&d), [Some([12, 25]), Some([0, 13])]);
        assert!(d.seats.iter().all(|s| s.shown));
        assert_eq!(d.reveal, Reveal::Partial, "the delay has not passed");
    }

    #[test]
    fn turning_reveal_off_keeps_mucked_cards_private_for_good() {
        let h = hand(None, false);
        let far = Viewer {
            player: None,
            now: u64::MAX,
        };
        let d = HandDetail::of(&h, far, policy(60, false), None);
        assert_eq!(cards(&d), [None, None]);
        assert_eq!((d.reveal, d.reveal_at), (Reveal::Partial, None));
        // Their own cards stay visible to the players.
        let own = Viewer {
            player: Some(A),
            now: u64::MAX,
        };
        let d = HandDetail::of(&h, own, policy(60, false), None);
        assert_eq!(cards(&d), [Some([12, 25]), None]);
    }

    #[test]
    fn tournament_hands_wait_for_the_tournament_to_finish() {
        let h = hand(Some(Uuid::from_u128(5)), false);
        let far = Viewer {
            player: None,
            now: u64::MAX - 1,
        };
        let d = HandDetail::of(&h, far, policy(60, true), None);
        assert_eq!(cards(&d), [None, None]);
        assert_eq!(d.reveal_at, None, "unknown while the tournament runs");
        let d = HandDetail::of(
            &h,
            Viewer {
                player: None,
                now: 100_000,
            },
            policy(60, true),
            Some(50_000),
        );
        assert_eq!(d.reveal_at, Some(110_000));
        assert_eq!(cards(&d), [None, None]);
        let d = HandDetail::of(
            &h,
            Viewer {
                player: None,
                now: 110_000,
            },
            policy(60, true),
            Some(50_000),
        );
        assert_eq!(cards(&d), [Some([12, 25]), Some([0, 13])]);
    }

    #[test]
    fn summary_and_streets_describe_the_hand() {
        let h = hand(None, true);
        let d = HandDetail::of(
            &h,
            Viewer {
                player: None,
                now: 0,
            },
            policy(60, true),
            None,
        );
        assert_eq!(d.summary.pot, 9, "pots plus rake");
        assert_eq!(d.summary.winners.len(), 1);
        assert_eq!(d.summary.winners[0].name, "ann");
        assert_eq!(d.streets.flop, Some(vec![1, 2, 3]));
        assert_eq!(d.streets.turn, Some(vec![4]));
        assert_eq!(d.streets.river, None);
        assert_eq!(d.actions[0].player, A);
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["actions"][0]["type"], "small_blind");
        assert_eq!(json["actions"][0]["street"], "preflop");
        assert_eq!(json["id"], h.id.to_string());
    }

    #[test]
    fn the_stored_form_holds_no_deck() {
        let json = serde_json::to_string(&hand(None, false)).unwrap();
        assert!(!json.contains("deck"));
        assert_eq!(
            serde_json::from_str::<StoredHand>(&json).unwrap(),
            hand(None, false)
        );
    }

    #[test]
    fn cursors_round_trip_and_reject_garbage() {
        let cursor = Cursor {
            ended_at: 1_700_000_000_123,
            id: Uuid::from_u128(42),
        };
        assert_eq!(Cursor::decode(&cursor.encode()), Some(cursor));
        for bad in ["", "!!!", "bm9wZQ", &URL_SAFE_NO_PAD.encode("1:notauuid")] {
            assert_eq!(Cursor::decode(bad), None, "{bad:?}");
        }
    }
}

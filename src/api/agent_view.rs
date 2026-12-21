//! Compact views for AI agents.
//!
//! The table and hand views the web client draws from are positional and
//! complete: nine seat slots whether occupied or not, every flag even at its
//! default, cards as numbers, the table's whole configuration and a `names`
//! map next to the seats. That is the right shape for a renderer and a poor one
//! for a language model, which pays for every token it reads. The views here
//! carry the same facts for an agent and nothing else:
//!
//! * only occupied seats are listed, each with its name and id, and a flag
//!   appears only when it is set (`folded`, `all_in`, `leaving`, ...);
//! * cards are two-character strings (`As`, `Td`, `2c`), the notation every
//!   model knows;
//! * static table data (`name`, `asset`, `size`, `blinds`) appears once per
//!   table, and a turn is just the table view (the revision, deadline and ids
//!   a caller needs are in it);
//! * the legal actions are one object, and only when it is the viewer's turn.
//!
//! They serve `GET /v1/me/turns`, the `format=compact` option of the table and
//! hand endpoints and the structured content of the MCP tools, so the REST and
//! MCP shapes are identical. The text summaries of the MCP tools are rendered
//! from these same structs ([`super::mcp::text`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    games::{TableDetail, TournamentTableDetail, Turn, TurnView, Turns},
    history::{DetailAction, HandDetail, HandSummary},
    poker::engine::{HandCategory, HandView, LegalActions, LoggedAction, LoggedKind, Street},
};

const RANKS: [char; 13] = [
    '2', '3', '4', '5', '6', '7', '8', '9', 'T', 'J', 'Q', 'K', 'A',
];
/// Suit order of the engine's card numbers: clubs, diamonds, hearts, spades.
const SUITS: [char; 4] = ['c', 'd', 'h', 's'];

/// `As` for card number `0..52` (suit-major, deuce first).
pub fn card(c: u8) -> String {
    let rank = RANKS[usize::from(c % 13)];
    let suit = SUITS[usize::from(c / 13).min(3)];
    format!("{rank}{suit}")
}

/// The notation of every card in `cs`.
pub fn cards(cs: &[u8]) -> Vec<String> {
    cs.iter().map(|c| card(*c)).collect()
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Which shape an endpoint answers with (query `format`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// The complete view the web client uses.
    #[default]
    Full,
    /// The compact view of this module.
    Compact,
}

/// Query of the endpoints that offer both shapes.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatQuery {
    /// `full` (default) or `compact`.
    #[serde(default)]
    pub format: Format,
}

/// A reply in the shape the caller asked for.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Shaped<F, C> {
    /// [`Format::Full`].
    Full(F),
    /// [`Format::Compact`].
    Compact(C),
}

impl FormatQuery {
    /// A cash table in the requested shape.
    pub fn cash(self, detail: TableDetail) -> Shaped<TableDetail, AgentTable> {
        match self.format {
            Format::Full => Shaped::Full(detail),
            Format::Compact => Shaped::Compact(cash_table(&detail)),
        }
    }

    /// A tournament table in the requested shape.
    pub fn tournament(
        self,
        detail: TournamentTableDetail,
    ) -> Shaped<TournamentTableDetail, AgentTable> {
        match self.format {
            Format::Full => Shaped::Full(detail),
            Format::Compact => Shaped::Compact(tournament_table(&detail)),
        }
    }
}

/// What a legal-action list may contain, in the order shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentLegal {
    /// Action names to send: `fold`, `check`, `call`, `raise`, `all_in`.
    pub actions: Vec<&'static str>,
    /// Chips a call costs (only with `call`).
    #[serde(skip_serializing_if = "is_zero")]
    pub to_call: u64,
    /// Smallest and largest `to` of a `raise`: the total bet on this street.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raise_to: Option<[u64; 2]>,
    /// The `to` of an all-in, which can be a short call or a short raise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_in_to: Option<u64>,
}

impl AgentLegal {
    fn of(legal: &LegalActions) -> Self {
        let mut actions = Vec::new();
        if legal.can_fold {
            actions.push("fold");
        }
        if legal.can_check {
            actions.push("check");
        }
        if legal.can_call {
            actions.push("call");
        }
        let raise_to = legal
            .min_raise_to
            .zip(legal.max_raise_to)
            .map(|(a, b)| [a, b]);
        if raise_to.is_some() {
            actions.push("raise");
        }
        if legal.all_in_to.is_some() {
            actions.push("all_in");
        }
        Self {
            actions,
            to_call: if legal.can_call { legal.to_call } else { 0 },
            raise_to,
            all_in_to: legal.all_in_to,
        }
    }
}

/// An occupied seat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AgentSeat {
    /// Seat index.
    pub seat: usize,
    /// Account id (for notes).
    pub player: Uuid,
    /// Display name.
    pub name: String,
    /// Chips behind.
    pub stack: u64,
    /// Played by an AI agent.
    #[serde(skip_serializing_if = "is_false")]
    pub agent: bool,
    /// The latest key's public benchmark alias, only with profile consent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_alias: Option<String>,
    /// Leaves when the hand ends.
    #[serde(skip_serializing_if = "is_false")]
    pub leaving: bool,
    /// Not dealt into the hand in progress.
    #[serde(skip_serializing_if = "is_false")]
    pub waiting: bool,
    /// Folded in this hand.
    #[serde(skip_serializing_if = "is_false")]
    pub folded: bool,
    /// All in.
    #[serde(skip_serializing_if = "is_false")]
    pub all_in: bool,
    /// Chips wagered on the current street.
    #[serde(skip_serializing_if = "is_zero")]
    pub bet: u64,
    /// Hole cards: yours, or tabled at showdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<String>>,
    /// Category of the hand the seat showed at showdown (`pair`, `flush`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hand: Option<String>,
    /// The five cards of that hand, most significant first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<Vec<String>>,
    /// Chips won from the finished hand.
    #[serde(skip_serializing_if = "is_zero")]
    pub won: u64,
}

/// A winner of one pot of a finished hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentPotWinner {
    /// Seat index.
    pub seat: usize,
    /// Chips won from this pot.
    pub amount: u64,
    /// Category of the winning hand, when shown at showdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hand: Option<String>,
    /// The five cards of the winning hand, when shown at showdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<Vec<String>>,
}

/// One awarded pot of a finished hand (the main pot first, then side pots).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentPot {
    /// Chips awarded, after the rake.
    pub amount: u64,
    /// Who won them.
    pub winners: Vec<AgentPotWinner>,
}

fn pot_winner(
    seat: usize,
    amount: u64,
    hand: Option<&HandCategory>,
    best: Option<&[u8; 5]>,
) -> AgentPotWinner {
    AgentPotWinner {
        seat,
        amount,
        hand: hand.map(snake),
        best: best.map(|b| cards(b)),
    }
}

/// A table as one viewer sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AgentTable {
    /// Cash table id (cash tables only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Uuid>,
    /// Tournament id (tournament tables only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tournament: Option<Uuid>,
    /// Table number within the tournament (tournament tables only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_no: Option<u32>,
    /// Display name (cash tables only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Asset id (cash tables only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// Number of seats at the table.
    pub size: usize,
    /// Small and big blind (tournament tables: of the hand, once dealt).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blinds: Option<[u64; 2]>,
    /// Revision to send with an action.
    pub revision: u64,
    /// When the current actor times out, Unix ms (only during a hand).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_deadline: Option<u64>,
    /// Number of the latest hand.
    pub hand: u64,
    /// The viewer's seat, when seated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub you: Option<usize>,
    /// Seat of the dealer button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<usize>,
    /// Seats that posted the small and the big blind (with a hand).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blind_seats: Option<[usize; 2]>,
    /// `preflop`, `flop`, `turn` or `river` (with a hand).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub street: Option<Street>,
    /// The hand is over (its results are in `pots` and the seats' `won`).
    #[serde(skip_serializing_if = "is_false")]
    pub finished: bool,
    /// The awarded pots of a finished hand, main pot first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pots: Vec<AgentPot>,
    /// Community cards.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub board: Vec<String>,
    /// Chips in the pot.
    #[serde(skip_serializing_if = "is_zero")]
    pub pot: u64,
    /// The bet to match on this street.
    #[serde(skip_serializing_if = "is_zero")]
    pub bet: u64,
    /// Seat to act.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<usize>,
    /// What the viewer may do (only at the viewer's turn).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legal: Option<AgentLegal>,
    /// Smallest and largest buy-in of a viewer who is not seated (cash).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buy_in: Option<[u64; 2]>,
    /// The occupied seats.
    pub seats: Vec<AgentSeat>,
    /// The current hand's blinds and actions by street, in the format of
    /// [`AgentStreet`] (the board is in `board`, so `dealt` is left empty).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AgentStreet>,
}

/// One occupied seat before the hand is merged in.
struct SeatFacts<'a> {
    player: Uuid,
    stack: u64,
    agent: bool,
    agent_alias: Option<&'a str>,
    leaving: bool,
    in_hand: bool,
}

/// What both kinds of table share.
struct Shared<'a> {
    names: &'a BTreeMap<Uuid, String>,
    seats: Vec<Option<SeatFacts<'a>>>,
    hand: Option<&'a HandView>,
    hand_live: bool,
    dealt: Option<&'a [Option<Uuid>]>,
    hand_number: u64,
    you: Option<usize>,
    button: Option<usize>,
    revision: u64,
    turn_deadline: Option<u64>,
}

fn assemble(s: Shared<'_>) -> AgentTable {
    let seats = s
        .seats
        .iter()
        .enumerate()
        .filter_map(|(index, seat)| {
            let seat = seat.as_ref()?;
            // A seat can change owners while the last result is on show.
            let hand = s.hand.filter(|_| {
                s.dealt
                    .is_none_or(|dealt| dealt.get(index) == Some(&Some(seat.player)))
            });
            let player = hand
                .and_then(|h| h.players.get(index))
                .filter(|p| p.occupied);
            Some(AgentSeat {
                seat: index,
                player: seat.player,
                name: s
                    .names
                    .get(&seat.player)
                    .cloned()
                    .unwrap_or_else(|| seat.player.to_string()),
                stack: seat.stack,
                agent: seat.agent,
                agent_alias: seat.agent_alias.map(str::to_owned),
                leaving: seat.leaving,
                waiting: s.hand_live && !seat.in_hand,
                folded: player.is_some_and(|p| p.folded),
                all_in: player.is_some_and(|p| p.all_in && !p.folded),
                bet: player.map_or(0, |p| p.street_bet),
                cards: player.and_then(|p| p.hole_cards).map(|c| cards(&c)),
                hand: player.and_then(|p| p.hand.as_ref()).map(snake),
                best: player.and_then(|p| p.best).map(|b| cards(&b)),
                won: hand
                    .and_then(|h| h.payouts.get(index))
                    .copied()
                    .unwrap_or(0),
            })
        })
        .collect();
    let hand = s.hand;
    AgentTable {
        size: s.seats.len(),
        revision: s.revision,
        turn_deadline: s
            .turn_deadline
            .filter(|_| hand.is_some_and(|h| !h.finished)),
        hand: s.hand_number,
        you: s.you,
        button: s.button,
        blind_seats: hand.map(|h| [h.small_blind_seat, h.big_blind_seat]),
        street: hand.map(|h| h.street),
        finished: hand.is_some_and(|h| h.finished),
        pots: hand.map_or_else(Vec::new, |h| {
            h.pots
                .iter()
                .map(|pot| AgentPot {
                    amount: pot.amount,
                    winners: pot
                        .winners
                        .iter()
                        .map(|w| pot_winner(w.seat, w.amount, w.hand.as_ref(), w.best.as_ref()))
                        .collect(),
                })
                .collect()
        }),
        board: hand.map_or_else(Vec::new, |h| cards(&h.board)),
        pot: hand.map_or(0, |h| h.pot),
        bet: hand.map_or(0, |h| h.current_bet),
        actor: hand.filter(|h| !h.finished).and_then(|h| h.actor),
        legal: hand
            .filter(|h| h.actor.is_some() && h.actor == s.you)
            .and_then(|h| h.legal.as_ref())
            .map(AgentLegal::of),
        actions: hand.map_or_else(Vec::new, |h| group_streets(&h.actions, |_| &[][..])),
        seats,
        ..AgentTable::default()
    }
}

/// A cash table in the compact shape.
pub fn cash_table(d: &TableDetail) -> AgentTable {
    let v = &d.table;
    let mut table = assemble(Shared {
        names: &d.names,
        seats: v
            .seats
            .iter()
            .map(|s| {
                s.as_ref().map(|s| SeatFacts {
                    player: s.player,
                    stack: s.stack,
                    agent: s.agent,
                    agent_alias: s.agent_alias.as_deref(),
                    leaving: s.leaving,
                    in_hand: s.in_hand,
                })
            })
            .collect(),
        hand: v.hand.as_ref(),
        hand_live: v.hand_live,
        dealt: v.dealt.as_deref(),
        hand_number: v.hand_number,
        you: v.you,
        button: v.button,
        revision: d.revision,
        turn_deadline: d.turn_deadline,
    });
    table.table = Some(d.id);
    table.name = Some(d.name.clone());
    table.asset = Some(d.asset.clone());
    table.blinds = Some([v.config.small_blind, v.config.big_blind]);
    table.buy_in = d
        .buy_in
        .filter(|_| v.you.is_none())
        .map(|range| [range.min, range.max]);
    table
}

/// A tournament table in the compact shape.
pub fn tournament_table(d: &TournamentTableDetail) -> AgentTable {
    let v = &d.table;
    let mut table = assemble(Shared {
        names: &d.names,
        seats: v
            .seats
            .iter()
            .map(|s| {
                s.as_ref().map(|s| SeatFacts {
                    player: s.player,
                    stack: s.stack,
                    agent: s.agent,
                    agent_alias: s.agent_alias.as_deref(),
                    leaving: false,
                    in_hand: s.in_hand,
                })
            })
            .collect(),
        hand: v.hand.as_ref(),
        hand_live: v.hand_live,
        dealt: v.dealt.as_deref(),
        hand_number: v.hand_number,
        you: v.you,
        button: v.button,
        revision: d.revision,
        turn_deadline: d.turn_deadline,
    });
    table.tournament = Some(d.tournament);
    table.table_no = Some(v.id);
    table.blinds = v.hand.as_ref().map(|h| [h.small_blind, h.big_blind]);
    table
}

/// The table behind a pending turn.
fn turn_table(turn: &Turn) -> AgentTable {
    match &turn.view {
        TurnView::Cash(d) => cash_table(d),
        TurnView::Tournament(d) => tournament_table(d),
    }
}

/// `GET /v1/me/turns`: the tables to act at, each the compact view of the
/// table (its `revision`, `turn_deadline` and ids are in it).
#[derive(Debug, Clone, Serialize)]
pub struct AgentTurns {
    /// Tables where it is the account's turn.
    pub turns: Vec<AgentTable>,
    /// Seats the account holds: cash seats and running tournament tables.
    pub seats: usize,
}

impl AgentTurns {
    /// The compact form of `turns`.
    pub fn of(turns: &Turns) -> Self {
        Self {
            turns: turns.turns.iter().map(turn_table).collect(),
            seats: turns.seats,
        }
    }
}

// ---- hands ------------------------------------------------------------------

/// A seat of a finished hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentHandSeat {
    /// Seat index.
    pub seat: usize,
    /// Account id.
    pub player: Uuid,
    /// Display name when the hand was played.
    pub name: String,
    /// Chips behind when the hand was dealt.
    pub stack: u64,
    /// Hole cards, when the viewer may see them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<String>>,
    /// The cards were tabled at showdown.
    #[serde(skip_serializing_if = "is_false")]
    pub shown: bool,
    /// Category of the hand the seat showed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hand: Option<String>,
    /// The five cards of that hand, most significant first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<Vec<String>>,
}

/// One betting round of a finished hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentStreet {
    /// The round.
    pub street: Street,
    /// Cards dealt at the start of the round (not the cumulative board).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dealt: Vec<String>,
    /// What happened, in order, as `"<seat> <type> [<chips> [to <total>]]"`:
    /// `"2 raise 6 to 8"` is seat 2 raising with 6 more chips, which makes its
    /// street total 8; checks and folds carry no numbers. The seat comes first
    /// because names may contain spaces; `seats` maps it to the player.
    pub actions: Vec<String>,
}

/// Chips a player won from a finished hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentWinner {
    /// Seat index.
    pub seat: usize,
    /// Display name.
    pub name: String,
    /// Chips won over all pots.
    pub amount: u64,
    /// Category of the winning hand, when shown at showdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hand: Option<String>,
    /// The five cards of the winning hand, when shown at showdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<Vec<String>>,
}

/// A finished hand as one viewer may see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentHand {
    /// Hand id, for `GET /v1/hands/{id}`.
    pub id: Uuid,
    /// Hand number at its table.
    pub hand: u64,
    /// Cash table id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Uuid>,
    /// Tournament id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tournament: Option<Uuid>,
    /// Tournament table number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_no: Option<u32>,
    /// Asset id.
    pub asset: String,
    /// Small and big blind.
    pub blinds: [u64; 2],
    /// Ante per player.
    #[serde(skip_serializing_if = "is_zero")]
    pub ante: u64,
    /// Seat of the dealer button.
    pub button: usize,
    /// Chips contested.
    pub pot: u64,
    /// The whole board.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub board: Vec<String>,
    /// Everyone dealt in.
    pub seats: Vec<AgentHandSeat>,
    /// The betting by round (absent in summaries).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub streets: Vec<AgentStreet>,
    /// Who won chips, over all pots.
    pub winners: Vec<AgentWinner>,
    /// The awarded pots, main pot first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pots: Vec<AgentPot>,
    /// Chips the house took.
    #[serde(skip_serializing_if = "is_zero")]
    pub rake: u64,
}

/// The fields of an action log entry that [`group_streets`] renders.
struct Act {
    street: Street,
    seat: usize,
    kind: LoggedKind,
    amount: u64,
    to: u64,
}

impl From<&LoggedAction> for Act {
    fn from(a: &LoggedAction) -> Self {
        Self {
            street: a.street,
            seat: a.seat,
            kind: a.kind,
            amount: a.amount,
            to: a.to,
        }
    }
}

impl From<&DetailAction> for Act {
    fn from(a: &DetailAction) -> Self {
        Self {
            street: a.street,
            seat: a.seat,
            kind: a.kind,
            amount: a.amount,
            to: a.to,
        }
    }
}

/// Groups an action log by street. `dealt` gives the cards dealt at the
/// start of a street.
fn group_streets<'a, A: 'a>(
    log: impl IntoIterator<Item = &'a A>,
    dealt: impl Fn(Street) -> &'a [u8],
) -> Vec<AgentStreet>
where
    Act: From<&'a A>,
{
    let mut streets: Vec<AgentStreet> = Vec::new();
    for a in log.into_iter().map(Act::from) {
        if streets.last().is_none_or(|t| t.street != a.street) {
            streets.push(AgentStreet {
                street: a.street,
                dealt: cards(dealt(a.street)),
                actions: Vec::new(),
            });
        }
        let mut line = format!("{} {}", a.seat, snake(&a.kind));
        if !matches!(a.kind, LoggedKind::Fold | LoggedKind::Check) {
            line.push_str(&format!(" {}", a.amount));
            if matches!(
                a.kind,
                LoggedKind::Bet | LoggedKind::Raise | LoggedKind::AllIn
            ) {
                line.push_str(&format!(" to {}", a.to));
            }
        }
        if let Some(street) = streets.last_mut() {
            street.actions.push(line);
        }
    }
    streets
}

fn snake<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// A hand in the compact shape. With `actions` false the betting is left out
/// (the summary form).
pub fn hand(d: &HandDetail, actions: bool) -> AgentHand {
    let s = &d.summary;
    let name_of = |seat: usize| {
        d.seats
            .iter()
            .find(|x| x.seat == seat)
            .map_or_else(|| format!("seat {seat}"), |x| x.name.clone())
    };
    let streets = if actions {
        group_streets(&d.actions, |street| match street {
            Street::Preflop => &[][..],
            Street::Flop => d.streets.flop.as_deref().unwrap_or_default(),
            Street::Turn => d.streets.turn.as_deref().unwrap_or_default(),
            Street::River => d.streets.river.as_deref().unwrap_or_default(),
        })
    } else {
        Vec::new()
    };
    // What each seat won over all pots, with the first hand it showed.
    let mut won: BTreeMap<usize, AgentWinner> = BTreeMap::new();
    for w in d.pots.iter().flat_map(|p| &p.winners) {
        let entry = won.entry(w.seat).or_insert_with(|| AgentWinner {
            seat: w.seat,
            name: name_of(w.seat),
            amount: 0,
            hand: None,
            best: None,
        });
        entry.amount += w.amount;
        if entry.hand.is_none() {
            entry.hand = w.hand.as_ref().map(snake);
            entry.best = w.best.map(|b| cards(&b));
        }
    }
    let mut winners: Vec<AgentWinner> = won.into_values().filter(|w| w.amount > 0).collect();
    winners.sort_by(|a, b| b.amount.cmp(&a.amount).then(a.seat.cmp(&b.seat)));
    AgentHand {
        id: s.id,
        hand: s.hand_number,
        table: s.table,
        tournament: s.tournament,
        table_no: s.table_number,
        asset: s.asset.clone(),
        blinds: [s.small_blind, s.big_blind],
        ante: s.ante,
        button: d.button,
        pot: s.pot,
        board: cards(&s.board),
        seats: d
            .seats
            .iter()
            .map(|x| AgentHandSeat {
                seat: x.seat,
                player: x.player,
                name: x.name.clone(),
                stack: x.stack,
                cards: x.cards.map(|c| cards(&c)),
                shown: x.shown,
                hand: x.hand.as_ref().map(snake),
                best: x.best.map(|b| cards(&b)),
            })
            .collect(),
        streets,
        winners,
        pots: d
            .pots
            .iter()
            .map(|pot| AgentPot {
                amount: pot.amount,
                winners: pot
                    .winners
                    .iter()
                    .map(|w| pot_winner(w.seat, w.amount, w.hand.as_ref(), w.best.as_ref()))
                    .collect(),
            })
            .collect(),
        rake: d.rake,
    }
}

/// `format=compact` of a hand endpoint, or the full detail.
pub fn hand_reply(format: Format, detail: HandDetail) -> Shaped<HandDetail, AgentHand> {
    match format {
        Format::Full => Shaped::Full(detail),
        Format::Compact => Shaped::Compact(hand(&detail, true)),
    }
}

/// A finished hand in a list: who played, the board and who won.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentHandLine {
    /// Hand id, for `GET /v1/hands/{id}`.
    pub id: Uuid,
    /// Hand number at its table.
    pub hand: u64,
    /// Cash table id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Uuid>,
    /// Tournament id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tournament: Option<Uuid>,
    /// Tournament table number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_no: Option<u32>,
    /// Asset id.
    pub asset: String,
    /// Small and big blind.
    pub blinds: [u64; 2],
    /// Chips contested.
    pub pot: u64,
    /// The whole board.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub board: Vec<String>,
    /// Display names of everyone dealt in.
    pub players: Vec<String>,
    /// Who won chips, best first.
    pub winners: Vec<AgentLineWinner>,
}

/// A winner in a [`AgentHandLine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentLineWinner {
    /// Display name.
    pub name: String,
    /// Chips won.
    pub amount: u64,
}

impl AgentHandLine {
    /// The compact form of a listed hand.
    pub fn of(s: &HandSummary) -> Self {
        Self {
            id: s.id,
            hand: s.hand_number,
            table: s.table,
            tournament: s.tournament,
            table_no: s.table_number,
            asset: s.asset.clone(),
            blinds: [s.small_blind, s.big_blind],
            pot: s.pot,
            board: cards(&s.board),
            players: s.players.iter().map(|p| p.name.clone()).collect(),
            winners: s
                .winners
                .iter()
                .map(|w| AgentLineWinner {
                    name: w.name.clone(),
                    amount: w.amount,
                })
                .collect(),
        }
    }
}

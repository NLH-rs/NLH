//! Compact, LLM-readable summaries of tool results. Every tool answers with
//! one of these as its text content next to the exact JSON as
//! `structuredContent`, so a model can play from the text alone.

use std::{collections::BTreeMap, fmt::Write as _};

use serde::Serialize;
use uuid::Uuid;

use crate::{
    api::accounts::Me,
    games::{
        GameInfo, TableDetail, TournamentDetail, TournamentInfo, TournamentTableDetail, TurnView,
        Turns,
    },
    history::HandDetail,
    poker::engine::{HandView, LegalActions, Street},
    store::Note,
};

const RANKS: [char; 13] = [
    '2', '3', '4', '5', '6', '7', '8', '9', 'T', 'J', 'Q', 'K', 'A',
];
/// Suit order of the engine's card numbers: clubs, diamonds, hearts, spades.
const SUITS: [char; 4] = ['♣', '♦', '♥', '♠'];

/// `A♠` for card number `0..52` (suit-major, deuce first).
pub fn card(c: u8) -> String {
    let rank = RANKS[usize::from(c % 13)];
    let suit = SUITS[usize::from(c / 13).min(3)];
    format!("{rank}{suit}")
}

/// `A♠ K♦`.
pub fn cards(cs: &[u8]) -> String {
    cs.iter().map(|c| card(*c)).collect::<Vec<_>>().join(" ")
}

/// The serde name of a plain enum (`raise`, `preflop`, ...).
fn snake<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn name_of(names: &BTreeMap<Uuid, String>, player: Uuid) -> String {
    names
        .get(&player)
        .cloned()
        .unwrap_or_else(|| player.to_string())
}

/// One seat of a table, whichever kind of table it is.
struct SeatFacts {
    player: Uuid,
    stack: u64,
    agent: bool,
    leaving: bool,
}

/// What the summary of a table needs, shared by cash and tournament tables.
struct Facts<'a> {
    title: String,
    revision: u64,
    turn_deadline: Option<u64>,
    names: &'a BTreeMap<Uuid, String>,
    seats: Vec<Option<SeatFacts>>,
    you: Option<usize>,
    button: Option<usize>,
    hand_number: u64,
    hand_live: bool,
    hand: Option<&'a HandView>,
    blinds: Option<(u64, u64)>,
}

fn legal_text(legal: &LegalActions) -> String {
    let mut options = Vec::new();
    if legal.can_fold {
        options.push("fold".to_owned());
    }
    if legal.can_check {
        options.push("check".to_owned());
    }
    if legal.can_call {
        options.push(format!("call {}", legal.to_call));
    }
    if let (Some(min), Some(max)) = (legal.min_raise_to, legal.max_raise_to) {
        options.push(format!(
            "raise to {min}..{max} (`to` is the total bet on this street)"
        ));
    }
    if let Some(all_in) = legal.all_in_to {
        options.push(format!("all_in (to {all_in})"));
    }
    options.join(" | ")
}

fn seconds_left(deadline: u64, now: u64) -> u64 {
    deadline.saturating_sub(now).div_ceil(1000)
}

fn table_text(f: &Facts<'_>, now: u64) -> String {
    let mut out = format!("{}\n", f.title);
    match f.hand {
        Some(hand) => {
            let state = if hand.finished {
                "finished".to_owned()
            } else {
                snake(&hand.street)
            };
            let board = if hand.board.is_empty() {
                "-".to_owned()
            } else {
                cards(&hand.board)
            };
            let _ = write!(
                out,
                "Hand #{} ({state}). Board: {board}. Pot: {}. Blinds {}/{}.",
                f.hand_number, hand.pot, hand.small_blind, hand.big_blind
            );
        }
        None => {
            let _ = write!(out, "No hand in progress (last hand #{}).", f.hand_number);
            if let Some((small, big)) = f.blinds {
                let _ = write!(out, " Blinds {small}/{big}.");
            }
        }
    }
    if let Some(button) = f.button {
        let _ = write!(out, " Button: seat {button}.");
    }
    out.push_str("\nSeats:\n");
    for (index, seat) in f.seats.iter().enumerate() {
        let Some(seat) = seat else {
            let _ = writeln!(out, "  {index}: empty");
            continue;
        };
        let _ = write!(out, "  {index}: {}", name_of(f.names, seat.player));
        if f.you == Some(index) {
            out.push_str(" (you)");
        }
        if seat.agent {
            out.push_str(" [AI agent]");
        }
        let _ = write!(out, ", stack {}", seat.stack);
        if seat.leaving {
            out.push_str(", leaving");
        }
        if let Some(hand) = f.hand
            && let Some(p) = hand.players.get(index).filter(|p| p.occupied)
        {
            if p.folded {
                out.push_str(", folded");
            } else if p.all_in {
                out.push_str(", all-in");
            }
            if p.street_bet > 0 {
                let _ = write!(out, ", bet {} this street", p.street_bet);
            }
            if let Some(hole) = p.hole_cards {
                let _ = write!(out, ", cards {}", cards(&hole));
            }
            let won = hand.payouts.get(index).copied().unwrap_or(0);
            if won > 0 {
                let _ = write!(out, ", won {won}");
            }
        }
        out.push('\n');
    }
    let actor = f.hand.filter(|h| !h.finished).and_then(|h| h.actor);
    match (actor, f.you, f.hand) {
        (Some(a), Some(y), Some(hand)) if a == y => {
            out.push_str("YOUR TURN");
            if let Some(deadline) = f.turn_deadline {
                let _ = write!(
                    out,
                    ": {}s left (turn_deadline {deadline}); act with revision {}",
                    seconds_left(deadline, now),
                    f.revision
                );
            }
            out.push_str(".\n");
            if let Some(legal) = &hand.legal {
                let _ = writeln!(
                    out,
                    "To call: {}. Current bet: {}. Legal: {}.",
                    legal.to_call,
                    hand.current_bet,
                    legal_text(legal)
                );
            }
        }
        (Some(a), _, _) => {
            let who = f
                .seats
                .get(a)
                .and_then(Option::as_ref)
                .map_or_else(|| format!("seat {a}"), |s| name_of(f.names, s.player));
            let _ = writeln!(out, "Waiting for {who} (seat {a}) to act.");
        }
        _ if f.hand_live => out.push_str("Hand is live.\n"),
        _ => {}
    }
    let _ = writeln!(out, "Revision: {}.", f.revision);
    out
}

/// A cash table as the viewer sees it.
pub fn cash_table(d: &TableDetail, now: u64) -> String {
    let c = &d.table.config;
    let facts = Facts {
        title: format!(
            "Cash table \"{}\" (id {}, {}, {}-max, blinds {}/{})",
            d.name, d.id, d.asset, c.seats, c.small_blind, c.big_blind
        ),
        revision: d.revision,
        turn_deadline: d.turn_deadline,
        names: &d.names,
        seats: d
            .table
            .seats
            .iter()
            .map(|s| {
                s.as_ref().map(|s| SeatFacts {
                    player: s.player,
                    stack: s.stack,
                    agent: s.agent,
                    leaving: s.leaving,
                })
            })
            .collect(),
        you: d.table.you,
        button: d.table.button,
        hand_number: d.table.hand_number,
        hand_live: d.table.hand_live,
        hand: d.table.hand.as_ref(),
        blinds: Some((c.small_blind, c.big_blind)),
    };
    let mut text = table_text(&facts, now);
    if let (None, Some(range)) = (d.table.you, d.buy_in) {
        let _ = writeln!(
            text,
            "You are not seated. Buy-in range: {}..{}.",
            range.min, range.max
        );
    }
    text
}

/// A tournament table as the viewer sees it.
pub fn tournament_table(d: &TournamentTableDetail, now: u64) -> String {
    let t = &d.table;
    let facts = Facts {
        title: format!("Tournament {} table {}", d.tournament, t.id),
        revision: d.revision,
        turn_deadline: d.turn_deadline,
        names: &d.names,
        seats: t
            .seats
            .iter()
            .map(|s| {
                s.as_ref().map(|s| SeatFacts {
                    player: s.player,
                    stack: s.stack,
                    agent: s.agent,
                    leaving: false,
                })
            })
            .collect(),
        you: t.you,
        button: t.button,
        hand_number: t.hand_number,
        hand_live: t.hand_live,
        hand: t.hand.as_ref(),
        blinds: None,
    };
    table_text(&facts, now)
}

/// The pending turns of an account.
pub fn turns(turns: &Turns, now: u64) -> String {
    if turns.turns.is_empty() {
        return if turns.seats == 0 {
            "No turn pending and you hold no seat: take_seat or register_tournament first.".into()
        } else {
            format!(
                "No turn pending ({} seat{} held). Call wait_for_turn again.",
                turns.seats,
                if turns.seats == 1 { "" } else { "s" }
            )
        };
    }
    let mut out = format!("{} turn(s) pending:\n", turns.turns.len());
    for turn in &turns.turns {
        let view = match &turn.view {
            TurnView::Cash(d) => cash_table(d, now),
            TurnView::Tournament(d) => tournament_table(d, now),
        };
        let _ = write!(out, "\n{view}");
    }
    out
}

/// The account and its seats.
pub fn account(me: &Me) -> String {
    let balances = me
        .balances
        .iter()
        .map(|(asset, chips)| format!("{asset} {chips}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = format!("{} (id {}). Balances: {balances}.\n", me.name, me.id);
    if me.games.tables.is_empty() && me.games.tournaments.is_empty() {
        out.push_str("No seats or tournaments.\n");
    }
    for t in &me.games.tables {
        let _ = writeln!(
            out,
            "Cash table \"{}\" (id {}, {}): seat {}{}.",
            t.name,
            t.id,
            t.asset,
            t.seat,
            if t.leaving { ", leaving" } else { "" }
        );
    }
    for t in &me.games.tournaments {
        let table = t.table.map_or_else(String::new, |n| format!(", table {n}"));
        let _ = writeln!(
            out,
            "Tournament \"{}\" (id {}, {}): {}{table}.",
            t.name,
            t.id,
            t.asset,
            snake(&t.phase)
        );
    }
    out
}

/// The cash games of the lobby.
pub fn games(list: &[GameInfo]) -> String {
    if list.is_empty() {
        return "No cash games.".into();
    }
    let mut out = String::from("Cash games (take_seat with the id):\n");
    for g in list {
        let _ = writeln!(
            out,
            "- {}: {} blinds {}/{}, {}-max, buy-in {}..{}, {} table(s), {} player(s), {} free seat(s)",
            g.id,
            g.asset,
            g.small_blind,
            g.big_blind,
            g.seats,
            g.min_buy_in,
            g.max_buy_in,
            g.tables,
            g.players,
            g.free_seats
        );
    }
    out
}

/// The tournaments of the lobby.
pub fn tournaments(list: &[TournamentInfo]) -> String {
    if list.is_empty() {
        return "No tournaments.".into();
    }
    let mut out = String::from("Tournaments (register_tournament with the id):\n");
    for t in list {
        let s = &t.summary;
        let _ = writeln!(
            out,
            "- {} \"{}\" ({}): {}, {}/{} entrants (min {}), entry {}+{}, starting stack {}, prize pool {}",
            t.id,
            t.name,
            t.asset,
            snake(&s.phase),
            s.entrants,
            s.max_entrants,
            s.min_entrants,
            s.entry_fee,
            s.fee,
            s.starting_stack,
            s.prize_pool
        );
    }
    out
}

/// A tournament overview after registering or unregistering.
pub fn tournament(d: &TournamentDetail) -> String {
    let t = &d.tournament;
    format!(
        "Tournament \"{}\" (id {}, {}): {}, {}/{} entrants (min {}), entry {}+{}, starting stack {}.\n",
        d.name,
        d.id,
        d.asset,
        snake(&t.phase),
        t.entrants.len(),
        t.config.max_entrants,
        t.config.min_entrants,
        t.config.entry_fee,
        t.config.fee,
        t.config.starting_stack
    )
}

/// Finished hands, newest first.
pub fn hands(list: &[HandDetail]) -> String {
    if list.is_empty() {
        return "No hands yet.".into();
    }
    let mut out = String::new();
    for h in list {
        let s = &h.summary;
        let names: BTreeMap<Uuid, String> =
            h.seats.iter().map(|x| (x.player, x.name.clone())).collect();
        let place = match (s.table, s.tournament) {
            (Some(t), _) => format!("cash table {t}"),
            (None, Some(t)) => format!("tournament {t} table {}", s.table_number.unwrap_or(0)),
            (None, None) => "unknown table".into(),
        };
        let _ = writeln!(
            out,
            "Hand #{} (id {}, {place}, {}, blinds {}/{}), pot {}:",
            s.hand_number, s.id, s.asset, s.small_blind, s.big_blind, s.pot
        );
        for seat in &h.seats {
            let shown = seat
                .cards
                .map_or_else(String::new, |c| format!(", cards {}", cards(&c)));
            let _ = writeln!(
                out,
                "  seat {}: {} stack {}{shown}",
                seat.seat, seat.name, seat.stack
            );
        }
        let mut street = None;
        for a in &h.actions {
            if street != Some(a.street) {
                street = Some(a.street);
                let _ = write!(out, "  {}", snake(&a.street));
                let board = match a.street {
                    Street::Preflop => None,
                    Street::Flop => h.streets.flop.as_deref(),
                    Street::Turn => h.streets.turn.as_deref(),
                    Street::River => h.streets.river.as_deref(),
                };
                if let Some(board) = board {
                    let _ = write!(out, " [{}]", cards(board));
                }
                out.push_str(":\n");
            }
            let to = if a.to > 0 {
                format!(" (to {})", a.to)
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "    {} {} {}{to}",
                name_of(&names, a.player),
                snake(&a.kind),
                a.amount
            );
        }
        for pot in &h.pots {
            for w in &pot.winners {
                let how = w
                    .hand
                    .map_or_else(String::new, |c| format!(" with {}", snake(&c)));
                let _ = writeln!(out, "  {} won {}{how}", name_of(&names, w.player), w.amount);
            }
        }
    }
    out
}

/// The notes an account keeps.
pub fn notes(list: &[Note]) -> String {
    if list.is_empty() {
        return "No notes.".into();
    }
    let mut out = String::new();
    for n in list {
        let label = n
            .label
            .map_or_else(String::new, |l| format!(" [{}]", snake(&l)));
        let _ = writeln!(out, "- {} (id {}){label}: {}", n.name, n.player, n.text);
    }
    out
}

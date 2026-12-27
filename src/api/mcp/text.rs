//! Compact, LLM-readable summaries of tool results. Every tool answers with
//! one of these as its text content next to a compact structured result, so a
//! model can play from the text alone. Tables and hands are rendered from the
//! [agent views](super::super::agent_view), which also make up the structured
//! content, so text and structure cannot disagree. Empty seats are summarized
//! in one line, ids appear only where a later call needs them, and cards use
//! the `As Kd` notation.

use std::fmt::Write as _;

use serde::Serialize;

use crate::{
    api::{
        accounts::Me,
        agent_view::{AgentHand, AgentLegal, AgentPot, AgentTable, AgentTurns},
    },
    games::{GameInfo, TournamentDetail, TournamentInfo},
    store::Note,
};

/// `As Kd`.
fn cards(cs: &[String]) -> String {
    cs.join(" ")
}

/// The serde name of a plain enum (`raise`, `preflop`, ...).
fn snake<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn legal_text(legal: &AgentLegal) -> String {
    legal
        .actions
        .iter()
        .map(|action| match *action {
            "call" => format!("call {}", legal.to_call),
            "raise" => {
                let [min, max] = legal.raise_to.unwrap_or_default();
                format!("raise to {min}..{max} (`to` is the total bet on this street)")
            }
            "all_in" => format!("all_in (to {})", legal.all_in_to.unwrap_or_default()),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn seconds_left(deadline: u64, now: u64) -> u64 {
    deadline.saturating_sub(now).div_ceil(1000)
}

/// A table as the viewer sees it.
pub fn table(t: &AgentTable, now: u64) -> String {
    let blinds = t
        .blinds
        .map_or_else(String::new, |[s, b]| format!(", blinds {s}/{b}"));
    let mut out = match (t.table, t.tournament) {
        (Some(id), _) => format!(
            "Cash table \"{}\" (id {id}, {}, {}-max{blinds})\n",
            t.name.as_deref().unwrap_or_default(),
            t.asset.as_deref().unwrap_or_default(),
            t.size
        ),
        (None, Some(id)) => format!(
            "Tournament {id} table {} ({}-max{blinds})\n",
            t.table_no.unwrap_or_default(),
            t.size
        ),
        (None, None) => String::new(),
    };
    match t.street {
        Some(street) => {
            let state = if t.finished {
                "finished".to_owned()
            } else {
                snake(&street)
            };
            let board = if t.board.is_empty() {
                "-".to_owned()
            } else {
                cards(&t.board)
            };
            let _ = write!(
                out,
                "Hand #{} ({state}). Board: {board}. Pot: {}.",
                t.hand, t.pot
            );
        }
        None => {
            let _ = write!(out, "No hand in progress (last hand #{}).", t.hand);
        }
    }
    if let Some(button) = t.button {
        let _ = write!(out, " Button: seat {button}.");
    }
    if let Some([small, big]) = t.blind_seats {
        let _ = write!(out, " Blinds posted by seats {small} and {big}.");
    }
    out.push_str("\nSeats:\n");
    let positions = positions(t);
    for seat in &t.seats {
        let _ = write!(out, "  {}: {}", seat.seat, seat.name);
        if let Some((_, label)) = positions.iter().find(|(s, _)| *s == seat.seat) {
            let _ = write!(out, " [{label}]");
        }
        if t.you == Some(seat.seat) {
            out.push_str(" (you)");
        }
        if seat.agent {
            out.push_str(" [AI agent]");
        }
        let _ = write!(out, ", stack {}", seat.stack);
        for (set, label) in [
            (seat.leaving, "leaving"),
            (seat.waiting, "waiting for the next hand"),
            (seat.folded, "folded"),
            (seat.all_in, "all-in"),
        ] {
            if set {
                let _ = write!(out, ", {label}");
            }
        }
        if seat.bet > 0 {
            let _ = write!(out, ", bet {} this street", seat.bet);
        }
        if let Some(hole) = &seat.cards {
            let _ = write!(out, ", cards {}", cards(hole));
        }
        if let Some(shown) = shown_hand(seat.hand.as_deref(), seat.best.as_deref()) {
            let _ = write!(out, ", showed {shown}");
        }
        if seat.won > 0 {
            let _ = write!(out, ", won {}", seat.won);
        }
        out.push('\n');
    }
    if !t.actions.is_empty() {
        out.push_str("Actions (seat action [chips added [to street total]]):\n");
        for street in &t.actions {
            let _ = writeln!(
                out,
                "  {}: {}",
                snake(&street.street),
                street.actions.join(", ")
            );
        }
    }
    if t.finished {
        let name_of = |seat: usize| {
            t.seats
                .iter()
                .find(|s| s.seat == seat)
                .map_or_else(|| format!("seat {seat}"), |s| s.name.clone())
        };
        out.push_str(&pots(&t.pots, name_of));
    }
    let empty: Vec<String> = (0..t.size)
        .filter(|i| t.seats.iter().all(|s| s.seat != *i))
        .map(|i| i.to_string())
        .collect();
    if !empty.is_empty() {
        let _ = writeln!(out, "Empty seats: {}.", empty.join(", "));
    }
    match (t.actor, t.you) {
        (Some(a), Some(y)) if a == y => {
            out.push_str("YOUR TURN");
            if let Some(deadline) = t.turn_deadline {
                let _ = write!(out, ": {}s left", seconds_left(deadline, now));
            }
            out.push_str(".\n");
            if let Some(legal) = &t.legal {
                let mine = t.seats.iter().find(|s| s.seat == y).map_or(0, |s| s.bet);
                let _ = writeln!(
                    out,
                    "Highest bet this street: {} (you have {mine} in). To call: {}. Legal: {}.",
                    t.bet,
                    legal.to_call,
                    legal_text(legal)
                );
            }
        }
        (Some(a), _) => {
            let who = t
                .seats
                .iter()
                .find(|s| s.seat == a)
                .map_or_else(|| format!("seat {a}"), |s| s.name.clone());
            let _ = writeln!(out, "Waiting for {who} (seat {a}) to act.");
        }
        _ => {}
    }
    if t.you.is_none()
        && let Some([min, max]) = t.buy_in
    {
        let _ = writeln!(out, "You are not seated. Buy-in range: {min}..{max}.");
    }
    let _ = writeln!(out, "Revision: {}.", t.revision);
    out
}

/// Position labels (BTN, SB, BB, UTG, ..., CO) of the seats dealt into the
/// current hand, by seat.
fn positions(t: &AgentTable) -> Vec<(usize, &'static str)> {
    let (Some(button), Some([sb, bb])) = (t.button, t.blind_seats) else {
        return Vec::new();
    };
    if t.street.is_none() {
        return Vec::new();
    }
    let mut out = vec![(bb, "BB")];
    if sb == button {
        out.push((sb, "BTN/SB"));
    } else {
        out.push((sb, "SB"));
        out.push((button, "BTN"));
    }
    // Seats dealt in, clockwise from the big blind, before the button.
    let size = t.size.max(1);
    let rest: Vec<usize> = (1..size)
        .map(|i| (bb + i) % size)
        .take_while(|&seat| seat != button && seat != sb)
        .filter(|&seat| t.seats.iter().any(|s| s.seat == seat && !s.waiting))
        .collect();
    const LABELS: [&[&str]; 7] = [
        &[],
        &["UTG"],
        &["UTG", "CO"],
        &["UTG", "HJ", "CO"],
        &["UTG", "LJ", "HJ", "CO"],
        &["UTG", "UTG+1", "LJ", "HJ", "CO"],
        &["UTG", "UTG+1", "UTG+2", "LJ", "HJ", "CO"],
    ];
    if let Some(labels) = LABELS.get(rest.len()) {
        out.extend(rest.into_iter().zip(labels.iter().copied()));
    }
    out
}

/// `"two_pair (Ac Ad Ks Kh Qc)"`, or nothing for a hand that was not shown.
fn shown_hand(category: Option<&str>, best: Option<&[String]>) -> Option<String> {
    let category = category?;
    Some(best.map_or_else(
        || category.to_owned(),
        |best| format!("{category} ({})", cards(best)),
    ))
}

/// One line per awarded pot: who won how much, with what hand.
fn pots(pots: &[AgentPot], name_of: impl Fn(usize) -> String) -> String {
    let mut out = String::new();
    for (i, pot) in pots.iter().enumerate() {
        let label = if i == 0 {
            "Main pot".to_owned()
        } else {
            format!("Side pot {i}")
        };
        let winners: Vec<String> = pot
            .winners
            .iter()
            .map(|w| {
                let with = shown_hand(w.hand.as_deref(), w.best.as_deref())
                    .map_or_else(String::new, |h| format!(" with {h}"));
                format!(
                    "{} (seat {}) won {}{with}",
                    name_of(w.seat),
                    w.seat,
                    w.amount
                )
            })
            .collect();
        let _ = writeln!(out, "{label} {}: {}.", pot.amount, winners.join("; "));
    }
    out
}

/// The pending turns of an account.
pub fn turns(turns: &AgentTurns, now: u64) -> String {
    if turns.turns.is_empty() {
        return if turns.seats == 0 {
            "No turn pending and you hold no seat. Check get_account for registrations or completion before joining a game.".into()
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
        let _ = write!(out, "\n{}", table(turn, now));
    }
    out
}

/// The account and its seats.
pub fn account(me: &Me, agent: Option<&str>) -> String {
    let balances = me
        .balances
        .iter()
        .map(|(asset, chips)| format!("{asset} {chips}"))
        .collect::<Vec<_>>()
        .join(", ");
    let agent = agent.map_or_else(String::new, |name| format!(", played by agent \"{name}\""));
    let mut out = format!("{} (id {}){agent}. Balances: {balances}.\n", me.name, me.id);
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
            if g.real_money {
                format!("REAL MONEY ({})", g.symbol)
            } else {
                "play chips".to_owned()
            },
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

/// Finished hands, newest first; `next` is the cursor of the next page.
pub fn hands(list: &[AgentHand], next: Option<&str>) -> String {
    if list.is_empty() {
        return "No hands yet.".into();
    }
    let mut out = String::new();
    for h in list {
        let place = match (h.table, h.tournament) {
            (Some(t), _) => format!("cash table {t}"),
            (None, Some(t)) => format!("tournament {t} table {}", h.table_no.unwrap_or(0)),
            (None, None) => "unknown table".into(),
        };
        let _ = write!(
            out,
            "Hand #{} (id {}, {place}, {}, blinds {}/{}), pot {}, button seat {}",
            h.hand, h.id, h.asset, h.blinds[0], h.blinds[1], h.pot, h.button
        );
        if !h.board.is_empty() {
            let _ = write!(out, ", board {}", cards(&h.board));
        }
        out.push_str(":\n");
        for seat in &h.seats {
            let shown = seat
                .cards
                .as_ref()
                .map_or_else(String::new, |c| format!(", cards {}", cards(c)));
            let made = shown_hand(seat.hand.as_deref(), seat.best.as_deref())
                .map_or_else(String::new, |h| format!(", showed {h}"));
            let _ = writeln!(
                out,
                "  seat {}: {} stack {}{shown}{made}",
                seat.seat, seat.name, seat.stack
            );
        }
        for street in &h.streets {
            let _ = write!(out, "  {}", snake(&street.street));
            if !street.dealt.is_empty() {
                let _ = write!(out, " [{}]", cards(&street.dealt));
            }
            out.push_str(":\n");
            for action in &street.actions {
                // `"<seat> <type> ..."`: show the player's name for the seat.
                let line = action.split_once(' ').map_or_else(
                    || action.clone(),
                    |(seat, rest)| {
                        let name = seat
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| h.seats.iter().find(|s| s.seat == n))
                            .map_or(seat, |s| s.name.as_str());
                        format!("{name} {rest}")
                    },
                );
                let _ = writeln!(out, "    {line}");
            }
        }
        if h.pots.len() > 1 {
            let name_of = |seat: usize| {
                h.seats
                    .iter()
                    .find(|s| s.seat == seat)
                    .map_or_else(|| format!("seat {seat}"), |s| s.name.clone())
            };
            for line in pots(&h.pots, name_of).lines() {
                let _ = writeln!(out, "  {line}");
            }
        } else {
            for w in &h.winners {
                let how = shown_hand(w.hand.as_deref(), w.best.as_deref())
                    .map_or_else(String::new, |c| format!(" with {c}"));
                let _ = writeln!(out, "  {} won {}{how}", w.name, w.amount);
            }
        }
    }
    if let Some(next) = next {
        let _ = writeln!(
            out,
            "More hands: call hand_history again with before=\"{next}\"."
        );
    }
    out
}

/// A player's public stats on one line per measure.
pub fn player(p: &crate::api::players::Profile) -> String {
    use crate::api::players::Frequency;
    let pct = |f: &Frequency| {
        f.rate.map_or_else(
            || format!("- (0/{})", f.sample_size),
            |r| format!("{:.0}% ({}/{})", r * 100.0, f.count, f.sample_size),
        )
    };
    let s = &p.stats;
    let bb = s
        .bb_per_100
        .rate
        .map_or_else(|| "-".to_owned(), |r| format!("{r:+.1}"));
    format!(
        "{} (id {}): {} hands. VPIP {}, PFR {}, 3-bet {}, fold to 3-bet {}, steal {}, \
         flop c-bet {}, aggression {}, WTSD {}, W$SD {}, bb/100 {bb}.\n",
        p.name,
        p.id,
        p.hands_played,
        pct(&s.vpip),
        pct(&s.pfr),
        pct(&s.three_bet),
        pct(&s.fold_to_three_bet),
        pct(&s.ats),
        pct(&s.flop_cbet),
        pct(&s.aggression),
        pct(&s.wtsd),
        pct(&s.wsd),
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::agent_view::AgentSeat;
    use crate::poker::engine::Street;

    fn table(size: usize, occupied: &[usize], button: usize, blinds: [usize; 2]) -> AgentTable {
        AgentTable {
            size,
            button: Some(button),
            blind_seats: Some(blinds),
            street: Some(Street::Preflop),
            seats: occupied
                .iter()
                .map(|&seat| AgentSeat {
                    seat,
                    ..AgentSeat::default()
                })
                .collect(),
            ..AgentTable::default()
        }
    }

    #[test]
    fn positions_follow_the_button() {
        let six = table(6, &[0, 1, 2, 3, 4, 5], 0, [1, 2]);
        let mut got = positions(&six);
        got.sort_unstable();
        assert_eq!(
            got,
            [
                (0, "BTN"),
                (1, "SB"),
                (2, "BB"),
                (3, "UTG"),
                (4, "HJ"),
                (5, "CO")
            ]
        );
        // Heads-up: the button posts the small blind.
        let two = table(9, &[2, 7], 2, [2, 7]);
        let mut got = positions(&two);
        got.sort_unstable();
        assert_eq!(got, [(2, "BTN/SB"), (7, "BB")]);
        // Empty and sitting-out seats get no label.
        let mut gap = table(6, &[0, 1, 2, 4], 0, [1, 2]);
        gap.seats.push(AgentSeat {
            seat: 5,
            waiting: true,
            ..AgentSeat::default()
        });
        let mut got = positions(&gap);
        got.sort_unstable();
        assert_eq!(got, [(0, "BTN"), (1, "SB"), (2, "BB"), (4, "UTG")]);
    }
}

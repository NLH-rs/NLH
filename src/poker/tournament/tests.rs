use super::*;
use crate::poker::testutil::{XorShift, random_action};

fn id(n: usize) -> Uuid {
    Uuid::from_u128(n as u128 + 1)
}

fn config() -> TournamentConfig {
    TournamentConfig {
        entry_fee: 100,
        fee: 10,
        min_entrants: 2,
        max_entrants: 100,
        starting_stack: 1500,
        level_secs: 60,
        blinds: vec![[10, 20], [20, 40], [50, 100]],
        payouts_bps: vec![5000, 3000, 2000],
    }
}

fn timing() -> TableTiming {
    TableTiming {
        turn_timeout_ms: 30_000,
        hand_delay_ms: 1_500,
        showdown_delay_ms: 1_500,
        showdown_pot_delay_ms: 0,
        max_missed_turns: 2,
    }
}

fn running(config: TournamentConfig, players: usize) -> Tournament {
    let mut t = Tournament::new(config).unwrap();
    for i in 0..players {
        t.register(id(i)).unwrap();
    }
    t.start(0).unwrap();
    t
}

fn sizes(t: &Tournament) -> Vec<usize> {
    t.tables.iter().map(Table::count).collect()
}

/// Eliminates an entrant outright (chip totals are not preserved).
fn knock_out(t: &mut Tournament, entrant: usize, now: u64) {
    for table in &mut t.tables {
        for seat in 0..table.seats.len() {
            if table.seats[seat] == Some(entrant) {
                table.seats[seat] = None;
                t.pending_busts.push(Bust {
                    entrant,
                    ended_at: now,
                    start_stack: t.entrants[entrant].stack,
                    table: table.id,
                    seat,
                });
            }
        }
    }
    t.entrants[entrant].stack = 0;
}

#[test]
fn validates_config() {
    assert!(Tournament::new(config()).is_ok());
    type Break = Box<dyn Fn(&mut TournamentConfig)>;
    let bad: Vec<Break> = vec![
        Box::new(|c| c.min_entrants = 1),
        Box::new(|c| c.max_entrants = 1),
        Box::new(|c| c.starting_stack = 0),
        Box::new(|c| c.starting_stack = u64::MAX),
        Box::new(|c| c.entry_fee = i64::MAX as u64),
        Box::new(|c| c.level_secs = 0),
        Box::new(|c| c.level_secs = u64::MAX),
        Box::new(|c| c.blinds.clear()),
        Box::new(|c| c.blinds[1] = [0, 5]),
        Box::new(|c| c.blinds[1] = [5, 5]),
        // Levels must increase: big strictly, small not decreasing.
        Box::new(|c| c.blinds[1] = [10, 20]),
        Box::new(|c| c.blinds[1] = [5, 40]),
        Box::new(|c| c.fee = i64::MAX as u64 / 100),
        Box::new(|c| c.payouts_bps = vec![]),
        Box::new(|c| c.payouts_bps = vec![9000, 999]),
        Box::new(|c| c.payouts_bps = vec![10_000, 0]),
        Box::new(|c| c.payouts_bps = vec![u16::MAX; 3]),
        Box::new(|c| {
            c.max_entrants = 2;
            c.payouts_bps = vec![4000, 3000, 3000];
        }),
    ];
    for (i, change) in bad.iter().enumerate() {
        let mut c = config();
        change(&mut c);
        let err = Tournament::new(c).unwrap_err();
        assert_eq!(err.code(), "invalid_config", "case {i}");
    }
    let mut free = config();
    free.entry_fee = 0;
    assert!(Tournament::new(free).is_ok());
}

#[test]
fn registration_start_cancel_and_refunds() {
    let mut t = Tournament::new(config()).unwrap();
    assert_eq!(t.chips_in_escrow(), 0);
    t.register(id(0)).unwrap();
    assert_eq!(t.register(id(0)), Err(RuleError::AlreadyRegistered));
    assert_eq!(t.start(0), Err(RuleError::TooFewEntrants));
    t.register(id(1)).unwrap();
    t.register(id(2)).unwrap();
    // Registration holds the whole buy-in, entry fee plus house fee.
    assert_eq!((t.entry_fee(), t.fee(), t.buy_in()), (100, 10, 110));
    assert_eq!(t.chips_in_escrow(), 330);
    assert_eq!(
        t.unregister(id(1)),
        Ok(Payout {
            player: id(1),
            chips: 110
        })
    );
    assert_eq!(t.unregister(id(1)), Err(RuleError::NotRegistered));
    assert_eq!(t.chips_in_escrow(), 220);
    assert_eq!(t.fees_collected(), 0);

    let mut cancelled = t.clone();
    let refunds = cancelled.cancel().unwrap();
    assert_eq!(refunds.iter().map(|p| p.chips).sum::<u64>(), 220);
    assert_eq!(refunds.len(), 2);
    assert_eq!(
        cancelled.fees_collected(),
        0,
        "a cancelled tournament owes no fee"
    );
    assert_eq!(cancelled.phase(), Phase::Cancelled);
    assert_eq!(cancelled.chips_in_escrow(), 0);
    assert_eq!(cancelled.cancel(), Err(RuleError::WrongPhase));
    assert_eq!(cancelled.register(id(5)), Err(RuleError::WrongPhase));

    t.start(10).unwrap();
    assert_eq!(t.phase(), Phase::Running);
    assert_eq!(t.start(10), Err(RuleError::WrongPhase));
    assert_eq!(t.register(id(5)), Err(RuleError::WrongPhase));
    assert_eq!(t.unregister(id(0)), Err(RuleError::WrongPhase));
    assert_eq!(t.cancel(), Err(RuleError::WrongPhase));
    // At the start the house fees (2 x 10) leave the escrow; the prize pool stays.
    assert_eq!(t.fees_collected(), 20);
    assert_eq!(t.chips_in_escrow(), 200);
    assert_eq!(t.prize_pool(), 200);

    let mut small = Tournament::new(TournamentConfig {
        max_entrants: 2,
        payouts_bps: vec![10_000],
        ..config()
    })
    .unwrap();
    small.register(id(0)).unwrap();
    small.register(id(1)).unwrap();
    assert!(small.is_full());
    assert_eq!(small.register(id(2)), Err(RuleError::TournamentFull));
}

#[test]
fn initial_seating_is_balanced_and_complete() {
    for n in [2, 9, 10, 18, 19, 28, 60, 100] {
        let t = running(config(), n);
        let tables = n.div_ceil(9);
        assert_eq!(t.tables.len(), tables, "n={n}");
        let sizes = sizes(&t);
        assert!(sizes.iter().max().unwrap() - sizes.iter().min().unwrap() <= 1);
        assert!(
            sizes.iter().all(|&s| (2..=9).contains(&s)),
            "n={n} {sizes:?}"
        );
        let mut seated: Vec<usize> = t
            .tables
            .iter()
            .flat_map(|t| t.seats.iter().flatten().copied())
            .collect();
        seated.sort_unstable();
        assert_eq!(seated, (0..n).collect::<Vec<_>>());
        for table in &t.tables {
            assert!(table.seats[table.button.unwrap()].is_some());
        }
    }
    // Seating and buttons are random, not registration order.
    let orders: std::collections::HashSet<Vec<Option<usize>>> = (0..30)
        .map(|_| running(config(), 9).tables[0].seats.clone())
        .collect();
    assert!(orders.len() > 20);
}

#[test]
fn blind_levels_follow_elapsed_time_and_last_repeats() {
    let mut t = Tournament::new(config()).unwrap();
    assert_eq!(t.blind_level(0), None);
    t.register(id(0)).unwrap();
    t.register(id(1)).unwrap();
    t.start(1_000).unwrap();
    let bb = |now| t.blind_level(now).unwrap().big_blind;
    assert_eq!(bb(0), 20);
    assert_eq!(bb(60_999), 20);
    assert_eq!(bb(61_000), 40);
    assert_eq!(bb(121_000), 100);
    assert_eq!(bb(u64::MAX), 100);
    assert_eq!(t.blind_level(61_000).unwrap().level, 2);
    let view = t.view(None, 61_000);
    assert_eq!(view.blind_level.unwrap().level, 2);
    assert_eq!(view.next_level_at, Some(121_000));
    assert_eq!(t.view(None, 500_000).next_level_at, None);
}

#[test]
fn hands_use_the_blinds_of_the_deal_time() {
    let mut t = running(config(), 2);
    t.tick(1_500, &timing());
    let view = t.table_view(0, None).unwrap().hand.unwrap();
    assert_eq!((view.small_blind, view.big_blind), (10, 20));
    let mut t = running(config(), 2);
    t.tick(130_000, &timing());
    let view = t.table_view(0, None).unwrap().hand.unwrap();
    assert_eq!((view.small_blind, view.big_blind), (50, 100));
}

#[test]
fn tables_deal_independently_after_the_delay() {
    let mut t = running(config(), 10);
    assert!(!t.tick(1_499, &timing()).changed);
    assert!(t.tables.iter().all(|t| !t.hand_live));
    let update = t.tick(1_500, &timing());
    assert!(update.changed && update.settlement.is_none());
    assert!(t.tables.iter().all(|t| t.hand_live && t.hand_number == 1));
    assert!(!t.tick(1_501, &timing()).changed);
}

#[test]
fn prize_split_floors_pays_remainder_to_first_and_renormalizes() {
    assert_eq!(split_prizes(1001, &[5000, 3000, 2000], 5), [501, 300, 200]);
    assert_eq!(split_prizes(1000, &[5000, 3000, 2000], 3), [500, 300, 200]);
    // Two entrants, three paid places: shares 5000:3000 renormalized.
    assert_eq!(split_prizes(1001, &[5000, 3000, 2000], 2), [626, 375]);
    assert_eq!(split_prizes(7, &[10_000], 2), [7]);
    assert_eq!(split_prizes(0, &[6000, 4000], 2), [0, 0]);
    let huge = i64::MAX as u64;
    let prizes = split_prizes(huge, &[3333, 3333, 3334], 3);
    assert_eq!(prizes.iter().sum::<u64>(), huge);
}

#[test]
fn busts_rank_by_time_then_starting_stack_then_seat() {
    let mut t = running(config(), 6);
    for (entrant, stack) in [(0, 500), (1, 900), (2, 900), (3, 100)] {
        t.entrants[entrant].stack = stack;
    }
    // Entrant 3 busts in an earlier hand; 0, 1, 2 together later.
    knock_out(&mut t, 3, 10);
    knock_out(&mut t, 1, 20);
    knock_out(&mut t, 0, 20);
    knock_out(&mut t, 2, 20);
    t.flush_busts();
    let order: Vec<usize> = t.eliminated.clone();
    // Worst first: 3 (earlier), 0 (smallest stack), then the 900s by seat.
    assert_eq!(order[0], 3);
    assert_eq!(order[1], 0);
    let places: Vec<_> = order
        .iter()
        .map(|&e| t.entrants[e].place.unwrap())
        .collect();
    assert_eq!(places, [6, 5, 4, 3]);
    assert!(t.entrants[order[2]].place > t.entrants[order[3]].place);
}

#[test]
fn break_and_balance_leave_one_table_set_within_one_player() {
    let mut t = running(config(), 19);
    assert_eq!(sizes(&t), [7, 6, 6]);
    let victims: Vec<usize> = t.tables[0]
        .seats
        .iter()
        .flatten()
        .copied()
        .take(4)
        .collect();
    for v in victims {
        knock_out(&mut t, v, 5);
    }
    assert!(t.after_change().is_none());
    // 15 players fit on two tables.
    let sizes = sizes(&t);
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert!(sizes.iter().max().unwrap() - sizes.iter().min().unwrap() <= 1);
    let mut seated: Vec<usize> = t
        .tables
        .iter()
        .flat_map(|t| t.seats.iter().flatten().copied())
        .collect();
    seated.sort_unstable();
    seated.dedup();
    assert_eq!(seated.len(), 15);
}

#[test]
fn only_tables_between_hands_give_up_players_and_movers_wait() {
    let mut t = running(config(), 18);
    assert_eq!(sizes(&t), [9, 9]);
    let victims: Vec<usize> = t.tables[0]
        .seats
        .iter()
        .flatten()
        .copied()
        .take(7)
        .collect();
    for v in victims {
        knock_out(&mut t, v, 5);
    }
    // The big table is mid-hand, so it must not donate.
    assert!(t.deal_table(1, 2_000));
    assert!(t.after_change().is_none());
    assert_eq!(sizes(&t), [2, 9]);
    assert_eq!(t.tables[1].count(), 9);

    // Once it is between hands, balance restores: 11 players, 2 tables.
    while t.tables[1].hand_live {
        let hand = t.tables[1].hand.as_ref().unwrap();
        let seat = hand.actor().unwrap();
        let player = t.entrants[t.tables[1].seats[seat].unwrap()].player;
        let table = t.tables[1].id;
        t.act(table, player, Action::Fold, 2_100).unwrap();
    }
    let sizes = sizes(&t);
    assert!(
        sizes.iter().max().unwrap() - sizes.iter().min().unwrap() <= 1,
        "{sizes:?}"
    );

    // A table that is idle breaks into a live one; the movers wait.
    let mut t = running(config(), 10);
    let (live, idle) = (0, 1);
    let victims: Vec<usize> = t.tables[idle]
        .seats
        .iter()
        .flatten()
        .copied()
        .take(3)
        .collect();
    let before = t.tables[idle].count();
    for v in victims {
        knock_out(&mut t, v, 5);
    }
    assert_eq!(before, 5);
    let idle_players: Vec<usize> = t.tables[idle].seats.iter().flatten().copied().collect();
    assert!(t.deal_table(live, 2_000));
    let live_id = t.tables[live].id;
    assert!(t.after_change().is_none());
    assert_eq!(t.tables.len(), 1, "7 players fit one table");
    assert_eq!(t.tables[0].id, live_id);
    for mover in idle_players {
        let table = &t.tables[0];
        let seat = table.seat_of(mover).unwrap();
        assert!(
            table.dealt[seat].is_none(),
            "movers are not in the live hand"
        );
        let player = t.entrants[mover].player;
        assert_eq!(
            t.table_summaries_with_players()
                .find_map(|(summary, mut players)| players
                    .any(|p| p == player)
                    .then_some(summary.id)),
            Some(live_id),
            "discovery follows the current seat before the mover is dealt in",
        );
        assert_eq!(
            t.act(live_id, player, Action::Fold, 2_001),
            Err(RuleError::NotYourTurn)
        );
        let view = t.table_view(live_id, Some(player)).unwrap();
        assert!(!view.seats[seat].as_ref().unwrap().in_hand);
        assert!(view.hand.unwrap().players[seat].hole_cards.is_none());
    }
}

#[test]
fn timeouts_check_or_fold_and_never_remove_players() {
    let timing = timing();
    let mut t = running(config(), 2);
    t.tick(1_500, &timing);
    let actor_before = t.tables[0].hand.as_ref().unwrap().actor();
    assert!(!t.tick(31_499, &timing).changed);
    // Heads-up the small blind faces the big blind and folds on timeout.
    let update = t.tick(31_500, &timing);
    assert!(update.changed);
    assert!(!t.tables[0].hand_live);
    assert!(t.entrants.iter().all(|e| e.place.is_none() && e.stack > 0));
    assert_eq!(t.tournament_chips(), 3000);
    assert!(actor_before.is_some());
    // Next hand after the delay; the clock restarts.
    assert!(!t.tick(32_000, &timing).changed);
    assert!(t.tick(33_000, &timing).changed);
    assert!(t.tables[0].hand_live);
}

#[test]
fn six_absent_players_cycle_at_the_final_level_then_split_once() {
    let mut t = running(
        TournamentConfig {
            max_entrants: 6,
            level_secs: 120,
            blinds: vec![
                [10, 20],
                [15, 30],
                [25, 50],
                [50, 100],
                [75, 150],
                [100, 200],
            ],
            ..config()
        },
        6,
    );
    t.set_inactivity_policy(1_000);
    let timing = timing();
    let first_deal = 600_000;
    let mut now = first_deal;
    assert!(t.tick(now, &timing).changed);
    for _ in 0..6 {
        let hand = t.table_view(0, None).unwrap().hand.unwrap();
        assert_eq!((hand.small_blind, hand.big_blind), (100, 200));
        for _ in 0..5 {
            now += timing.turn_timeout_ms;
            assert!(t.tick(now, &timing).changed);
        }
        assert!(!t.tables[0].hand_live);
        if t.tables[0].hand_number < 6 {
            now += timing.hand_delay_ms;
            assert!(t.tick(now, &timing).changed);
        }
    }
    // Reproduction of the stall: deck and initial button do not matter.
    // Every player lost and won the small blind once; nothing progressed.
    assert_eq!(t.phase(), Phase::Running);
    assert!(t.entrants.iter().all(|e| e.stack == 1_500));
    assert_eq!(t.chips_in_escrow(), 600);
    let deadline = first_deal + 1_000_000;
    assert_eq!(t.view(None, now).inactivity_deadline, Some(deadline));

    let update = t.tick(deadline, &timing);
    assert!(update.changed);
    assert_eq!(
        update.settlement.unwrap(),
        (0..6)
            .map(|i| Payout {
                player: id(i),
                chips: 100
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(t.phase(), Phase::Finished);
    assert!(t.summary().finished_inactive);
    assert_eq!(t.view(None, deadline).inactivity_deadline, None);
    assert!(t.standings().iter().all(|s| s.place == 1));
    assert_eq!(t.chips_in_escrow(), 0);
    assert_eq!(t.fees_collected(), 60);
    assert_eq!(t.tick(deadline + 1, &timing), TournamentUpdate::default());
}

#[test]
fn a_tick_before_next_due_changes_nothing() {
    let timing = timing();
    let mut t = running(config(), 12);
    assert_eq!(Tournament::new(config()).unwrap().next_due(&timing), None);
    let mut acted = 0;
    for step in 0..4_000u64 {
        let now = step * 1_100;
        let due = t.next_due(&timing);
        let update = t.tick(now, &timing);
        if due.is_none_or(|d| d > now) {
            assert_eq!(
                update,
                TournamentUpdate::default(),
                "step {step}: ticked at {now} before {due:?}"
            );
        }
        acted += usize::from(update.changed);
    }
    assert!(acted > 20, "the scenario must exercise the tournament");
    assert_eq!(
        t.next_due(&timing),
        None,
        "a finished tournament is never due"
    );
}

#[test]
fn inactivity_split_preserves_busted_places_and_pays_every_odd_chip() {
    let mut t = running(
        TournamentConfig {
            payouts_bps: vec![5001, 3000, 1999],
            ..config()
        },
        4,
    );
    knock_out(&mut t, 3, 100);
    knock_out(&mut t, 2, 200);
    t.last_activity_at = Some(0);
    let update = t.tick(DEFAULT_INACTIVITY_TIMEOUT_SECS * 1000, &timing());
    assert_eq!(
        t.standings()
            .iter()
            .map(|s| (s.place, s.prize))
            .collect::<Vec<_>>(),
        [(1, 161), (1, 160), (3, 79), (4, 0)]
    );
    assert_eq!(
        update
            .settlement
            .unwrap()
            .iter()
            .map(|p| p.chips)
            .sum::<u64>(),
        400
    );
    assert_eq!(t.chips_in_escrow(), 0);
}

#[test]
fn returning_player_can_act_while_an_inactive_tournament_drains() {
    let timing = timing();
    let mut t = running(config(), 6);
    t.set_inactivity_policy(31);
    t.tick(1_500, &timing);
    let deadline = 32_500;
    let update = t.tick(deadline, &timing);
    assert!(update.changed && update.settlement.is_none());
    assert!(t.tables[0].hand_live);
    assert_eq!(t.view(None, deadline).inactivity_deadline, Some(deadline));

    // The first actor timed out. Whoever's up now can still make a
    // voluntary move, even after the tournament deadline has arrived.
    let view = t.table_view(0, None).unwrap();
    let actor = view.hand.unwrap().actor.unwrap();
    let player = view.seats[actor].as_ref().unwrap().player;
    let update = t.act(0, player, Action::Fold, deadline + 1).unwrap();
    assert!(update.changed && update.settlement.is_none());
    assert_eq!(
        t.view(None, deadline + 1).inactivity_deadline,
        Some(deadline + 31_001)
    );
}

#[test]
fn views_hide_other_cards_and_the_deck_and_snapshots_roundtrip() {
    let mut t = running(config(), 10);
    t.tick(1_500, &timing());
    let table = &t.tables[0];
    let me = table.seats.iter().flatten().copied().next().unwrap();
    let player = t.entrants[me].player;
    let id = table.id;
    let mine = t.table_view(id, Some(player)).unwrap();
    let hand = mine.hand.as_ref().unwrap();
    let seat = mine.you.unwrap();
    assert!(hand.players[seat].hole_cards.is_some());
    assert_eq!(
        hand.players
            .iter()
            .filter(|p| p.hole_cards.is_some())
            .count(),
        1
    );
    // A player at the other table sees no cards here.
    let other = t.tables[1].seats.iter().flatten().copied().next().unwrap();
    let foreign = t.table_view(id, Some(t.entrants[other].player)).unwrap();
    assert!(
        foreign
            .hand
            .unwrap()
            .players
            .iter()
            .all(|p| p.hole_cards.is_none())
    );
    let overview = serde_json::to_string(&t.view(Some(player), 2_000)).unwrap();
    assert!(!overview.contains("deck") && !overview.contains("hole"));
    assert_eq!(t.table_view(99, None), Err(RuleError::UnknownTable));
    assert_eq!(t.view(Some(player), 0).your_table, Some(id));

    let json = serde_json::to_string(&t).unwrap();
    let restored: Tournament = serde_json::from_str(&json).unwrap();
    assert_eq!(
        serde_json::to_value(restored.table_view(id, Some(player)).unwrap()).unwrap(),
        serde_json::to_value(&mine).unwrap()
    );
    assert!(!format!("{t:?}").contains("hole"));
}

#[test]
fn act_validates_table_player_and_phase() {
    let mut t = Tournament::new(config()).unwrap();
    t.register(id(0)).unwrap();
    t.register(id(1)).unwrap();
    assert_eq!(t.act(0, id(0), Action::Fold, 0), Err(RuleError::WrongPhase));
    t.start(0).unwrap();
    assert_eq!(t.act(0, id(0), Action::Fold, 0), Err(RuleError::NoHand));
    assert_eq!(
        t.act(7, id(0), Action::Fold, 0),
        Err(RuleError::UnknownTable)
    );
    assert_eq!(
        t.act(0, id(9), Action::Fold, 0),
        Err(RuleError::NotRegistered)
    );
    t.tick(1_500, &timing());
    let actor = t.tables[0].hand.as_ref().unwrap().actor().unwrap();
    let actor_player = t.entrants[t.tables[0].seats[actor].unwrap()].player;
    let other = if actor_player == id(0) { id(1) } else { id(0) };
    assert_eq!(
        t.act(0, other, Action::Fold, 1_600),
        Err(RuleError::NotYourTurn)
    );
    assert_eq!(
        t.act(0, actor_player, Action::Check, 1_600),
        Err(RuleError::CannotCheck)
    );
}

/// Plays one randomized tournament to the end, checking invariants after
/// every step. Returns the number of hands dealt.
fn play_random_tournament(n: usize, seed: u64) -> u64 {
    let mut rng = XorShift::new(seed);
    let config = TournamentConfig {
        entry_fee: 1 + rng.below(1_000) as u64,
        fee: rng.below(120) as u64,
        min_entrants: 2,
        max_entrants: 60,
        starting_stack: 500 + rng.below(1_500) as u64,
        level_secs: 20,
        blinds: vec![
            [5, 10],
            [10, 20],
            [25, 50],
            [50, 100],
            [100, 200],
            [250, 500],
            [500, 1000],
        ],
        payouts_bps: vec![4500, 2500, 1500, 1000, 500],
    };
    let timing = timing();
    let mut t = Tournament::new(config.clone()).unwrap();
    for i in 0..n {
        t.register(id(i)).unwrap();
    }
    let pool = config.entry_fee * n as u64;
    let fees = config.fee * n as u64;
    assert_eq!(t.chips_in_escrow(), pool + fees);
    let total = config.starting_stack * n as u64;
    let mut now = 1_000_000_u64;
    t.start(now).unwrap();
    assert_eq!(t.fees_collected(), fees);
    assert_eq!(t.chips_in_escrow(), pool);
    let mut settlements = 0;
    let mut finished = false;
    for step in 0..400_000 {
        let live: Vec<u32> = t
            .tables
            .iter()
            .filter(|x| x.hand_live)
            .map(|x| x.id)
            .collect();
        let update = if !live.is_empty() && rng.below(10) < 7 {
            let table = live[rng.below(live.len())];
            let view = t.table_view(table, None).unwrap();
            let hand = view.hand.unwrap();
            let seat = hand.actor.expect("a live hand has an actor");
            let player = view.seats[seat].as_ref().unwrap().player;
            let action = random_action(&mut rng, &hand.legal.unwrap());
            t.act(table, player, action.clone(), now)
                .unwrap_or_else(|e| panic!("n={n} seed={seed} step={step}: {action:?}: {e}"))
        } else {
            // Mostly short waits; now and then a full timeout.
            now += if rng.below(25) == 0 {
                30_000
            } else {
                rng.below(2_500) as u64
            };
            t.tick(now, &timing)
        };
        if let Some(payouts) = &update.settlement {
            settlements += 1;
            assert!(!finished, "settlement emitted twice");
            assert_eq!(payouts.iter().map(|p| p.chips).sum::<u64>(), pool);
            assert!(payouts.iter().all(|p| p.chips > 0));
            assert_eq!(t.chips_in_escrow(), 0);
        }
        finished |= update.settlement.is_some();

        // Invariants.
        assert_eq!(t.tournament_chips(), total, "n={n} seed={seed} step={step}");
        let mut seated: Vec<usize> = t
            .tables
            .iter()
            .flat_map(|x| x.seats.iter().flatten().copied())
            .collect();
        seated.sort_unstable();
        let alive: Vec<usize> = (0..n).filter(|&i| t.entrants[i].place.is_none()).collect();
        if !finished {
            assert_eq!(seated, alive, "n={n} seed={seed} step={step}");
        }
        let counts = sizes(&t);
        assert!(counts.iter().all(|&c| c <= MAX_SEATS));
        if !finished {
            let min = *counts.iter().min().unwrap();
            for table in t.tables.iter().filter(|x| !x.hand_live) {
                assert!(
                    table.count() <= min + 1,
                    "n={n} seed={seed} step={step} {counts:?}"
                );
            }
            if t.tables.iter().all(|x| !x.hand_live) {
                assert_eq!(counts.len(), alive.len().div_ceil(MAX_SEATS), "{counts:?}");
                assert!(counts.iter().max().unwrap() - min <= 1, "{counts:?}");
            }
            assert_eq!(t.chips_in_escrow(), pool);
        }
        for table in t.tables.iter().filter(|x| x.hand_live) {
            assert!(table.count() >= 2);
        }
        if finished {
            break;
        }
    }
    assert!(finished, "n={n} seed={seed}: tournament did not finish");
    assert_eq!(settlements, 1);
    assert_eq!(t.phase(), Phase::Finished);
    assert_eq!(t.alive(), 1);
    let standings = t.standings();
    assert_eq!(standings.len(), n);
    let mut places: Vec<usize> = standings.iter().map(|s| s.place).collect();
    places.sort_unstable();
    assert_eq!(places, (1..=n).collect::<Vec<_>>());
    let mut players: Vec<Uuid> = standings.iter().map(|s| s.player).collect();
    players.sort_unstable();
    players.dedup();
    assert_eq!(players.len(), n);
    assert_eq!(standings.iter().map(|s| s.prize).sum::<u64>(), pool);
    assert_eq!(standings[0].place, 1);
    let winner = t.entrants.iter().find(|e| e.place == Some(1)).unwrap();
    assert_eq!(winner.stack, total, "the winner holds every chip");
    // Prizes are non-increasing with place and only paid places get any.
    for pair in standings.windows(2) {
        assert!(pair[0].prize >= pair[1].prize || pair[1].place > 5);
    }
    assert!(standings.iter().skip(5).all(|s| s.prize == 0));
    // No further movement after the end.
    assert!(!t.tick(now + 1_000_000, &timing).changed);
    assert_eq!(t.cancel(), Err(RuleError::WrongPhase));
    t.tables.iter().map(|x| x.hand_number).sum()
}

#[test]
fn table_revisions_follow_deals_actions_moves_and_restore() {
    let mut tour = running(config(), 20);
    tour.stamp_tables(1);
    assert_eq!(tour.changed_tables(1).count(), 3);
    assert!(tour.tick(2_000, &timing()).changed);
    tour.stamp_tables(2);
    assert_eq!(tour.changed_tables(2).count(), 3);
    let table = tour.tables[1].id;
    let (actor, _) = tour.turn_mark_at(table).unwrap();
    tour.act(table, actor, Action::Fold, 2_000).unwrap();
    tour.stamp_tables(3);
    assert_eq!(tour.changed_tables(3).collect::<Vec<_>>(), [table]);
    let view = tour.view(Some(actor), 2_000);
    assert_eq!(view.your_table, Some(table));
    for entrant in &view.entrants {
        let id = entrant.table.unwrap();
        let at_table = tour.table_view(id, Some(entrant.player)).unwrap();
        assert_eq!(
            at_table.seats[at_table.you.unwrap()]
                .as_ref()
                .unwrap()
                .stack,
            entrant.stack
        );
    }
    let mut restored: Tournament =
        serde_json::from_value(serde_json::to_value(&tour).unwrap()).unwrap();
    restored.stamp_tables(3);
    assert_eq!(restored.changed_tables(3).count(), 3);
    assert!(restored.same_running_seats(&tour));
    assert!(restored.tick(32_000, &timing()).changed);
    restored.stamp_tables(4);
    assert_eq!(restored.changed_tables(4).count(), 3);

    let mut idle = running(config(), 19);
    let eliminated = idle.tables[2].seats[0].unwrap();
    knock_out(&mut idle, eliminated, 1);
    idle.stamp_tables(1);
    let old = idle.clone();
    let moved = idle.tables[0].seats[0].unwrap();
    idle.move_player(moved, 0);
    idle.stamp_tables(2);
    assert!(!idle.same_running_seats(&old));
    assert_eq!(idle.changed_tables(2).count(), 2);
}

#[test]
fn random_tournaments_of_every_size_play_to_completion() {
    for n in 2..=60 {
        let hands = play_random_tournament(n, 1_000 + n as u64);
        assert!(hands >= 1);
    }
}

#[test]
fn more_random_tournaments_with_other_seeds() {
    for seed in 0..30 {
        let n = 2 + (seed as usize * 7) % 59;
        play_random_tournament(n, seed * 77 + 5);
    }
}

#[test]
fn finished_hands_are_queued_with_their_table_and_players() {
    let mut t = running(config(), 18);
    t.tick(1_500, &timing());
    assert!(t.take_completed().is_empty(), "live hands are not complete");
    let table = t.tables[0].id;
    assert_eq!(t.last_hand(table), None);
    // Fold around until the hand at that table ends.
    let mut now = 2_000;
    while t.tables[0].hand_live {
        let seat = t.tables[0].hand.as_ref().unwrap().actor().unwrap();
        let player = t.entrants[t.tables[0].seats[seat].unwrap()].player;
        t.act(table, player, Action::Fold, now).unwrap();
        now += 10;
    }
    let done = t.take_completed();
    assert_eq!(done.len(), 1);
    let hand = &done[0];
    assert_eq!((hand.table, hand.number), (Some(table), 1));
    assert_eq!(t.last_hand(table), Some(hand.id));
    assert_eq!(hand.players.iter().flatten().count(), 9);
    assert_eq!(hand.started_at, 1_500);
    assert_eq!(hand.ended_at, now - 10);
    assert_eq!(hand.record.big_blind, 20);
    assert!(t.take_completed().is_empty());
    // Restoring forgets what the tables still show, not the history link.
    let mut restored: Tournament =
        serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
    restored.clear_finished_hands();
    assert!(restored.table_view(table, None).unwrap().hand.is_none());
    assert!(
        restored
            .table_view(t.tables[1].id, None)
            .unwrap()
            .hand
            .is_some()
    );
    assert_eq!(restored.last_hand(table), Some(hand.id));
}

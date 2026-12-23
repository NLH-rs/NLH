use super::*;
use crate::poker::testutil::{XorShift, random_action};

fn config(seats: usize) -> CashConfig {
    CashConfig {
        seats,
        small_blind: 1,
        big_blind: 2,
        min_buy_in: 20,
        max_buy_in: 200,
        rake: Rake::NONE,
    }
}

#[test]
fn live_hand_and_widened_buy_ins_share_the_escrow_limit() {
    let mut table = CashTable::new(config(3)).unwrap();
    let max = i64::MAX as u64;
    assert_eq!(
        table.join_within(id(1), u64::MAX, None, 1..=u64::MAX),
        Err(RuleError::ChipOverflow)
    );
    table
        .join_within(id(1), max - 101, Some(0), 1..=max)
        .unwrap();
    table.join(id(2), 100, Some(1)).unwrap();
    table.deal(1).unwrap();
    assert!(table.hand_live());
    assert_eq!(table.chips_in_play(), max - 1);
    assert_eq!(table.join(id(3), 20, None), Err(RuleError::ChipOverflow));
    assert_eq!(table.rebuy(id(2), 2), Err(RuleError::ChipOverflow));
    assert_eq!(table.seat_of(id(3)), None);
    assert_eq!(table.chips_in_play(), max - 1);
    table.rebuy(id(2), 1).unwrap();
    assert_eq!(table.chips_in_play(), max);
}

#[test]
fn join_within_replaces_the_table_limits_for_one_join() {
    let mut table = CashTable::new(config(4)).expect("table");
    let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    // Widened above the maximum: only the given range counts.
    assert_eq!(
        table.join_within(a, 100, None, 300..=500),
        Err(RuleError::BuyInOutOfRange)
    );
    assert_eq!(
        table.join_within(a, 20, None, 300..=500),
        Err(RuleError::BuyInOutOfRange)
    );
    table.join_within(a, 300, None, 300..=500).expect("join");
    assert_eq!(table.stack_of(a), Some(300));
    // The plain join keeps the table limits, and seated players are refused.
    assert_eq!(table.join(b, 300, None), Err(RuleError::BuyInOutOfRange));
    assert_eq!(
        table.join_within(a, 300, None, 300..=500),
        Err(RuleError::AlreadySeated)
    );
    // Never an empty buy-in, whatever range is passed.
    assert_eq!(
        table.join_within(c, 0, None, 0..=10),
        Err(RuleError::BuyInOutOfRange)
    );
    table.join(b, 20, None).expect("plain join");
}

fn timing() -> TableTiming {
    TableTiming {
        turn_timeout_ms: 1_000,
        hand_delay_ms: 500,
        showdown_delay_ms: 500,
        showdown_pot_delay_ms: 0,
        max_missed_turns: 2,
    }
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn table_with(seats: usize, players: &[(u128, u64)]) -> CashTable {
    let mut table = CashTable::new(config(seats)).unwrap();
    for (i, &(player, buy_in)) in players.iter().enumerate() {
        table.join(id(player), buy_in, Some(i)).unwrap();
    }
    table
}

#[test]
fn validates_config() {
    assert!(CashTable::new(config(2)).is_ok());
    assert!(CashTable::new(config(9)).is_ok());
    let bad = [
        CashConfig {
            seats: 1,
            ..config(2)
        },
        CashConfig {
            seats: 10,
            ..config(2)
        },
        CashConfig {
            small_blind: 0,
            ..config(2)
        },
        CashConfig {
            small_blind: 2,
            ..config(2)
        },
        CashConfig {
            min_buy_in: 1,
            ..config(2)
        },
        CashConfig {
            max_buy_in: 19,
            ..config(2)
        },
        CashConfig {
            max_buy_in: i64::MAX as u64 / 2 + 1,
            ..config(2)
        },
        CashConfig {
            max_buy_in: u64::MAX,
            ..config(2)
        },
        CashConfig {
            rake: Rake {
                bps: 10_001,
                ..Rake::NONE
            },
            ..config(2)
        },
    ];
    for config in bad {
        let err = CashTable::new(config).unwrap_err();
        assert_eq!(err.code(), "invalid_config", "{config:?}");
    }
    let edge = CashConfig {
        max_buy_in: i64::MAX as u64 / 9,
        ..config(9)
    };
    assert!(CashTable::new(edge).is_ok());
}

#[test]
fn join_rules_and_random_seat() {
    let mut table = CashTable::new(config(3)).unwrap();
    assert_eq!(table.join(id(1), 19, None), Err(RuleError::BuyInOutOfRange));
    assert_eq!(
        table.join(id(1), 201, None),
        Err(RuleError::BuyInOutOfRange)
    );
    assert_eq!(
        table.join(id(1), 100, Some(3)),
        Err(RuleError::SeatUnavailable)
    );
    table.join(id(1), 100, Some(1)).unwrap();
    assert_eq!(table.join(id(1), 100, None), Err(RuleError::AlreadySeated));
    assert_eq!(
        table.join(id(2), 100, Some(1)),
        Err(RuleError::SeatUnavailable)
    );
    let seat = table.join(id(2), 100, None).unwrap();
    assert!([0, 2].contains(&seat));
    table.join(id(3), 100, None).unwrap();
    assert_eq!(table.join(id(4), 100, None), Err(RuleError::TableFull));
    assert_eq!(table.free_seats(), 0);
    assert_eq!(table.chips_in_play(), 300);

    // The random seat draw eventually uses every free seat.
    let mut seen = [false; 5];
    for _ in 0..200 {
        let mut table = CashTable::new(config(5)).unwrap();
        seen[table.join(id(1), 100, None).unwrap()] = true;
    }
    assert!(seen.iter().all(|&s| s));
}

#[test]
fn rebuy_rules() {
    let mut table = table_with(2, &[(1, 100)]);
    assert_eq!(table.rebuy(id(9), 10), Err(RuleError::NotSeated));
    assert_eq!(table.rebuy(id(1), 0), Err(RuleError::RebuyOutOfRange));
    assert_eq!(table.rebuy(id(1), 101), Err(RuleError::RebuyOutOfRange));
    assert_eq!(
        table.rebuy(id(1), u64::MAX),
        Err(RuleError::RebuyOutOfRange)
    );
    table.rebuy(id(1), 100).unwrap();
    assert_eq!(table.stack_of(id(1)), Some(200));
    assert_eq!(table.chips_in_play(), 200);
}

#[test]
fn leave_outside_a_hand_is_immediate() {
    let mut table = table_with(3, &[(1, 100), (2, 50)]);
    let outs = table.leave(id(2), 0).unwrap();
    assert_eq!(
        outs,
        [CashOut {
            player: id(2),
            chips: 50,
            reason: DepartureReason::Requested
        }]
    );
    assert_eq!(table.leave(id(2), 0), Err(RuleError::NotSeated));
    assert_eq!(table.chips_in_play(), 100);
}

#[test]
fn heads_up_transition_does_not_repeat_the_big_blind() {
    let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
    table.deal(0).unwrap();
    assert_eq!(table.hand.as_ref().unwrap().big_blind_seat(), 2);
    table.act(id(1), Action::Fold, 1).unwrap();
    let outs = table.act(id(2), Action::Fold, 2).unwrap();
    assert!(outs.is_empty());
    assert!(!table.hand_live());
    table.leave(id(1), 3).unwrap();
    table.deal(4).unwrap();
    assert_eq!(table.button, Some(2));
    assert_eq!(table.hand.as_ref().unwrap().big_blind_seat(), 1);
}

/// Folds or checks the live hand to its end.
fn play_out(table: &mut CashTable) {
    while let Some(actor) = table.actor() {
        let legal = table.view(None).hand.unwrap().legal.unwrap();
        let action = if legal.can_check {
            Action::Check
        } else {
            Action::Fold
        };
        table.act(actor, action, 1).unwrap();
    }
}

fn big_blinds(table: &CashTable) -> Vec<usize> {
    table
        .view(None)
        .hand
        .unwrap()
        .actions
        .iter()
        .filter(|a| a.kind == crate::poker::engine::LoggedKind::BigBlind)
        .map(|a| a.seat)
        .collect()
}

#[test]
fn entering_a_running_game_costs_one_big_blind() {
    let mut table = table_with(6, &[(1, 100), (2, 100), (3, 100), (4, 100)]);
    table.deal(0).unwrap();
    assert_eq!(big_blinds(&table), [2], "players who start together");
    play_out(&mut table);

    // Seat 3 is next in the big blind: leaving and coming back does not
    // dodge it, wherever the player sits down.
    table.leave(id(4), 1).unwrap();
    table.join(id(4), 100, Some(5)).unwrap();
    table.join(id(5), 100, Some(3)).unwrap();
    table.deal(2).unwrap();
    assert_eq!(big_blinds(&table), [3, 5], "5 is the big blind, 4 posts");
    play_out(&mut table);
    table.deal(3).unwrap();
    assert_eq!(big_blinds(&table).len(), 1, "it is due once");
    play_out(&mut table);
}

#[test]
fn a_small_blind_does_not_settle_the_entry_and_heads_up_owes_nothing() {
    let mut table = table_with(4, &[(1, 100), (2, 100), (3, 100)]);
    table.deal(0).unwrap();
    play_out(&mut table);
    // The button moves to seat 1; the newcomer in seat 2 pays the small blind.
    table.leave(id(3), 1).unwrap();
    table.join(id(4), 100, Some(2)).unwrap();
    table.deal(2).unwrap();
    assert_eq!(table.hand.as_ref().unwrap().small_blind_seat(), 2);
    assert_eq!(big_blinds(&table), [0]);
    play_out(&mut table);
    table.deal(3).unwrap();
    assert_eq!(big_blinds(&table), [1, 2], "on the button, still owing");
    play_out(&mut table);

    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    table.deal(0).unwrap();
    play_out(&mut table);
    table.leave(id(1), 1).unwrap();
    table.join(id(3), 100, Some(2)).unwrap();
    table.deal(2).unwrap();
    assert_eq!(big_blinds(&table).len(), 1);
}

#[test]
fn mid_hand_join_waits_and_hand_privacy_follows_the_dealt_player() {
    let mut table = table_with(4, &[(1, 100), (2, 100)]);
    assert_eq!(table.view(None).hand, None);
    table.deal(0).unwrap();
    table.join(id(3), 100, Some(2)).unwrap();
    assert!(!table.view(Some(id(3))).seats[2].as_ref().unwrap().in_hand);
    assert_eq!(table.chips_in_play(), 300);
    // The late joiner cannot act and sees no hole cards.
    assert_eq!(
        table.act(id(3), Action::Fold, 1),
        Err(RuleError::NotYourTurn)
    );
    let late = table.view(Some(id(3)));
    assert!(late.dealt.is_none());
    assert!(
        late.hand
            .unwrap()
            .players
            .iter()
            .all(|p| p.hole_cards.is_none())
    );
    let actor = table.actor().unwrap();
    let other = if actor == id(1) { id(2) } else { id(1) };
    let mine = table.view(Some(actor)).hand.unwrap();
    assert_eq!(
        mine.players
            .iter()
            .filter(|p| p.hole_cards.is_some())
            .count(),
        1
    );
    assert!(
        table.view(Some(other)).hand.unwrap().players[table.seat_of(actor).unwrap()]
            .hole_cards
            .is_none()
    );
    // Finish the hand; the next occupant of a vacated seat sees no old cards.
    table.act(actor, Action::Fold, 2).unwrap();
    table.leave(id(1), 3).unwrap();
    table.join(id(4), 100, Some(0)).unwrap();
    let result = table.view(Some(id(4)));
    assert_eq!(result.seats[0].as_ref().unwrap().player, id(4));
    assert_eq!(
        result.dealt.unwrap(),
        [Some(id(1)), Some(id(2)), None, None]
    );
    let newcomer = result.hand.unwrap();
    assert!(newcomer.players.iter().all(|p| p.hole_cards.is_none()));
    assert!(table.deal(10).is_ok());
}

#[test]
fn leaving_mid_hand_folds_on_turn_and_pays_out_at_hand_end() {
    let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
    table.deal(0).unwrap();
    let actor = table.actor().unwrap();
    // The small blind acts right after the button (the first actor).
    let sb_seat = table.view(None).hand.unwrap().small_blind_seat;
    let other = table.seats[sb_seat].as_ref().unwrap().player;
    assert_ne!(actor, other);
    // A non-actor leaves: marked, not removed, still counted in chips.
    let outs = table.leave(other, 5).unwrap();
    assert!(outs.is_empty());
    assert!(table.is_leaving(other));
    assert_eq!(table.rebuy(other, 10), Err(RuleError::PlayerLeaving));
    assert_eq!(table.chips_in_play(), 300);
    // Once the action reaches them they are folded without waiting.
    table.act(actor, Action::Call, 6).unwrap();
    assert_ne!(table.actor(), Some(other));
    assert!(table.view(None).hand.unwrap().players[sb_seat].folded);
    // Finish the hand: the leaver is removed with their remaining stack.
    let mut released = Vec::new();
    let mut now = 7;
    while let Some(actor) = table.actor() {
        let legal = table.view(None).hand.unwrap().legal.unwrap();
        let action = if legal.can_check {
            Action::Check
        } else {
            Action::Call
        };
        released.extend(table.act(actor, action, now).unwrap());
        now += 1;
    }
    assert!(!table.hand_live());
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].player, other);
    assert_eq!(released[0].reason, DepartureReason::Requested);
    assert_eq!(released[0].chips, 99, "the small blind was lost");
    assert!(!table.contains(other));
    assert_eq!(table.chips_in_play() + released[0].chips, 300);
}

#[test]
fn leaving_actor_is_folded_immediately_and_hand_end_releases_them() {
    let mut table = table_with(2, &[(1, 100), (2, 100)]);
    table.deal(0).unwrap();
    let actor = table.actor().unwrap();
    let outs = table.leave(actor, 1).unwrap();
    // Heads-up: the fold ends the hand, so the leaver is removed now.
    assert_eq!(outs.len(), 1);
    assert_eq!(outs[0].player, actor);
    assert_eq!(outs[0].chips + table.chips_in_play(), 200);
    assert!(!table.hand_live());
    assert_eq!(table.occupied(), 1);
}

#[test]
fn queued_departure_keeps_the_turn_and_survives_a_snapshot() {
    let timing = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
    table.deal(0).unwrap();
    let actor = table.actor().unwrap();
    let due = table.next_due(&timing);
    assert!(table.leave_after_hand(actor, 1).unwrap().is_empty());
    let mut table: CashTable =
        serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
    assert!(table.is_leaving(actor));
    assert_eq!(table.next_due(&timing), due);
    assert!(!table.tick(2, &timing).changed);
    assert_eq!(table.actor(), Some(actor));
    table.act(actor, Action::Call, 3).unwrap();
    let mut released = Vec::new();
    let mut now = 4;
    while let Some(current) = table.actor() {
        let legal = table.view(None).hand.unwrap().legal.unwrap();
        let action = if legal.can_check {
            Action::Check
        } else {
            Action::Call
        };
        released.extend(table.act(current, action, now).unwrap());
        now += 1;
    }
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].player, actor);
    assert_eq!(released[0].reason, DepartureReason::Requested);
    assert_eq!(table.chips_in_play() + released[0].chips, 300);
    assert!(!table.contains(actor));
    assert!(table.tick(now + 10_000, &timing).dealt);
    assert!(!table.contains(actor));
}

#[test]
fn timeouts_check_or_fold_and_remove_after_max_missed_turns() {
    let timing = timing();
    let mut table = table_with(2, &[(1, 100), (2, 100)]);
    table.deal(0).unwrap();
    assert!(!table.tick(999, &timing).changed);
    // Small blind faces the big blind: timeout folds, hand ends.
    let actor = table.actor().unwrap();
    let tick = table.tick(1_000, &timing);
    assert_eq!(tick.timed_out, [actor]);
    assert!(tick.changed && tick.cash_outs.is_empty());
    assert!(!table.hand_live());
    let view = table.view(None);
    let missed = |view: &CashView, p: Uuid| {
        view.seats
            .iter()
            .flatten()
            .find(|s| s.player == p)
            .unwrap()
            .missed_turns
    };
    assert_eq!(missed(&view, actor), 1);

    // Not dealt again before the hand delay.
    assert!(!table.ready_to_deal(1_499, &timing));
    assert!(table.ready_to_deal(1_500, &timing));
    assert!(!table.tick(1_499, &timing).dealt);
    assert!(table.tick(1_500, &timing).dealt);

    // Same player times out again: reaches the limit and is removed once
    // the hand ends. Whoever acts first heads-up is the small blind, who
    // must fold, so the hand ends on the timeout itself.
    let actor2 = table.actor().unwrap();
    let tick = table.tick(2_500, &timing);
    assert_eq!(tick.timed_out, [actor2]);
    if actor2 == actor {
        assert_eq!(tick.cash_outs.len(), 1);
        assert_eq!(tick.cash_outs[0].reason, DepartureReason::Inactive);
        assert!(!table.contains(actor));
    } else {
        assert_eq!(missed(&table.view(None), actor2), 1);
    }
    assert_eq!(
        table.chips_in_play() + tick.cash_outs.iter().map(|c| c.chips).sum::<u64>(),
        200
    );
}

#[test]
fn voluntary_action_resets_missed_turns() {
    let timing = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
    table.deal(0).unwrap();
    let slow = table.actor().unwrap();
    assert_eq!(table.tick(1_000, &timing).timed_out, [slow]);
    let seat = table.seat_of(slow).unwrap();
    assert_eq!(table.seats[seat].as_ref().unwrap().missed_turns, 1);
    // Everyone else calls and checks down; no more timeouts.
    let mut now = 1_000;
    let calm = |table: &mut CashTable, now: &mut u64, stop_at: Option<Uuid>| {
        while let Some(actor) = table.actor().filter(|&a| Some(a) != stop_at) {
            let legal = table.view(None).hand.unwrap().legal.unwrap();
            let action = if legal.can_check {
                Action::Check
            } else {
                Action::Call
            };
            table.act(actor, action, *now).unwrap();
            *now += 1;
        }
    };
    calm(&mut table, &mut now, None);
    assert!(!table.hand_live());
    now += 500;
    assert!(table.tick(now, &timing).dealt);
    calm(&mut table, &mut now, Some(slow));
    assert_eq!(table.actor(), Some(slow));
    let legal = table.view(None).hand.unwrap().legal.unwrap();
    let action = if legal.can_check {
        Action::Check
    } else {
        Action::Call
    };
    table.act(slow, action, now).unwrap();
    assert_eq!(table.seats[seat].as_ref().unwrap().missed_turns, 0);
}

#[test]
fn busted_player_is_removed_with_zero_chips() {
    let mut table = table_with(2, &[(1, 20), (2, 200)]);
    table.rebuy(id(1), 0).unwrap_err();
    table.deal(0).unwrap();
    let mut now = 0;
    let mut released = Vec::new();
    // Everyone shoves until the short stack loses (or the hand is a chop).
    while table.hand_live() {
        now += 1;
        let actor = table.actor().unwrap();
        let legal = table.view(None).hand.unwrap().legal.unwrap();
        let action = if legal.all_in_to.is_some() {
            Action::AllIn
        } else {
            Action::Call
        };
        released.extend(table.act(actor, action, now).unwrap());
    }
    let total: u64 = released.iter().map(|c| c.chips).sum::<u64>() + table.chips_in_play();
    assert_eq!(total, 220);
    for cash_out in &released {
        assert_eq!(cash_out.reason, DepartureReason::Busted);
        assert_eq!(cash_out.chips, 0);
    }
}

#[test]
fn snapshot_roundtrip_keeps_hand_but_views_never_show_the_deck() {
    let mut table = table_with(2, &[(1, 100), (2, 100)]);
    table.deal(0).unwrap();
    let actor = table.actor().unwrap();
    let json = serde_json::to_string(&table).unwrap();
    let mut restored: CashTable = serde_json::from_str(&json).unwrap();
    for t in [&mut table, &mut restored] {
        t.act(actor, Action::Call, 5).unwrap();
    }
    let viewer = Some(id(1));
    let a = serde_json::to_value(table.view(viewer)).unwrap();
    let b = serde_json::to_value(restored.view(viewer)).unwrap();
    assert_eq!(a, b);
    assert!(!a.to_string().contains("deck"));
    // The opponent's hole cards stay hidden from the viewer.
    let other = table.seat_of(id(2)).unwrap();
    assert!(a["hand"]["players"][other]["hole_cards"].is_null());
    assert!(!format!("{table:?}").contains("hole"));
    let spectator = table.view(None);
    assert!(
        spectator
            .hand
            .unwrap()
            .players
            .iter()
            .all(|p| p.hole_cards.is_none())
    );
    assert_eq!(table.summary().occupied, 2);
}

#[test]
fn tick_deals_when_two_players_are_funded() {
    let timing = timing();
    let mut table = table_with(3, &[(1, 100)]);
    assert!(!table.tick(0, &timing).dealt);
    assert_eq!(table.deal(0), Err(RuleError::NotEnoughPlayers));
    table.join(id(2), 100, None).unwrap();
    assert!(table.tick(0, &timing).dealt);
    assert_eq!(table.deal(0), Err(RuleError::HandInProgress));
    assert_eq!(table.view(None).hand_number, 1);
}

#[test]
fn chips_are_conserved_across_random_play() {
    conserve_chips(Rake::NONE);
}

#[test]
fn chips_plus_rake_are_conserved_across_random_play() {
    conserve_chips(Rake {
        bps: 500,
        cap: 6,
        no_flop_no_drop: true,
    });
    conserve_chips(Rake {
        bps: 10_000,
        cap: 0,
        no_flop_no_drop: false,
    });
}

/// Random joins, rebuys, leaves, actions and ticks; the chips in play plus
/// the rake the house took always equal buy-ins minus cash-outs.
fn conserve_chips(rake: Rake) {
    let players: Vec<Uuid> = (1..=12).map(id).collect();
    let timing = timing();
    let mut total_rake = 0;
    for seed in 0..150 {
        let mut rng = XorShift::new(seed);
        let mut table = CashTable::new(CashConfig {
            rake,
            ..config(2 + rng.below(8))
        })
        .unwrap();
        let mut expected = 0_u64;
        let mut now = 1_000_u64;
        let mut hands = 0;
        for step in 0..500 {
            let who = players[rng.below(players.len())];
            let seated_before: Vec<_> = table.players().collect();
            let mut outs = Vec::new();
            match rng.below(12) {
                0 | 1 => {
                    let buy_in = 20 + rng.below(181) as u64;
                    if table.join(who, buy_in, None).is_ok() {
                        expected += buy_in;
                    }
                }
                2 => outs.extend(table.leave(who, now).unwrap_or_default()),
                3 => {
                    let amount = 1 + rng.below(100) as u64;
                    if table.rebuy(who, amount).is_ok() {
                        expected += amount;
                    }
                }
                4..=7 => {
                    if let Some(actor) = table.actor() {
                        let legal = table.view(Some(actor)).hand.unwrap().legal.unwrap();
                        let action = random_action(&mut rng, &legal);
                        outs.extend(table.act(actor, action, now).expect("legal action"));
                    }
                }
                _ => {
                    now += rng.below(1_800) as u64;
                    let before = table.rake_taken();
                    let tick = table.tick(now, &timing);
                    assert_eq!(tick.rake, table.rake_taken() - before);
                    hands += usize::from(tick.dealt);
                    outs.extend(tick.cash_outs);
                }
            }
            for out in &outs {
                assert!(
                    seated_before.contains(&out.player),
                    "seed {seed} step {step}"
                );
                assert!(!table.contains(out.player), "seed {seed} step {step}");
                expected -= out.chips;
            }
            assert_eq!(
                table.chips_in_play() + table.rake_taken(),
                expected,
                "seed {seed} step {step}"
            );
            let view = table.view(None);
            for seat in view.seats.iter().flatten() {
                // Leavers exist only inside a live hand.
                assert!(!seat.leaving || view.hand_live, "seed {seed} step {step}");
                assert!(seat.stack > 0 || view.hand_live, "seed {seed} step {step}");
            }
            if !table.hand_live() {
                assert_eq!(
                    table.chips_in_play(),
                    table
                        .players()
                        .map(|p| table.stack_of(p).unwrap())
                        .sum::<u64>()
                );
            }
        }
        // Everyone leaves: leavers fold on their turn, the hand ends, and
        // every remaining chip comes back.
        for player in &players {
            if let Ok(outs) = table.leave(*player, now) {
                outs.iter().for_each(|o| expected -= o.chips);
            }
        }
        assert!(!table.hand_live() && table.is_empty(), "seed {seed}");
        // Once everybody left, only the house's rake is left of the chips.
        assert_eq!(expected, table.rake_taken(), "seed {seed}");
        assert_eq!(table.chips_in_play(), 0, "seed {seed}");
        assert!(hands > 0, "seed {seed}: no hand was ever dealt");
        total_rake += table.rake_taken();
    }
    assert_eq!(total_rake > 0, rake.bps > 0, "{rake:?}");
}

#[test]
fn rake_is_taken_when_a_hand_settles_and_reported_by_the_tick() {
    let mut cfg = config(2);
    cfg.rake = Rake {
        bps: 1_000,
        cap: 0,
        no_flop_no_drop: true,
    };
    let mut table = CashTable::new(cfg).unwrap();
    table.join(id(1), 100, Some(0)).unwrap();
    table.join(id(2), 100, Some(1)).unwrap();
    assert!(table.tick(0, &timing()).dealt);
    // Everybody all-in: the pot of 200 is raked 10%.
    let mut rake = 0;
    while let Some(actor) = table.actor() {
        let legal = table.view(Some(actor)).hand.unwrap().legal.unwrap();
        let action = if legal.all_in_to.is_some() {
            Action::AllIn
        } else {
            Action::Call
        };
        table.act(actor, action, 1).unwrap();
    }
    rake += table.rake_taken();
    assert_eq!(rake, 20);
    let view = table.view(None);
    assert_eq!(view.hand.unwrap().rake, 20);
    assert_eq!(view.config.rake.bps, 1_000);
    let stacks: u64 = table.players().filter_map(|p| table.stack_of(p)).sum();
    assert_eq!(stacks + rake, 200);
    assert_eq!(table.chips_in_play() + table.rake_taken(), 200);
}

#[test]
fn a_finished_hand_is_shown_for_its_display_window_only() {
    let t = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    assert!(table.tick(0, &t).dealt);
    let actor = table.actor().expect("a live hand");
    table
        .act(actor, Action::Fold, 10)
        .expect("fold ends the hand");
    assert!(!table.hand_live() && table.view(None).hand.is_some());
    // One player leaves between hands, so no next hand can be dealt.
    let other = if actor == id(1) { id(2) } else { id(1) };
    table.leave(other, 11).expect("leave");
    assert!(table.shows_hand());

    let quiet = table.tick(10 + t.hand_delay_ms - 1, &t);
    assert!(
        !quiet.changed && table.shows_hand(),
        "still within the window"
    );
    let cleared = table.tick(10 + t.hand_delay_ms, &t);
    assert!(cleared.changed && !cleared.dealt);
    let view = table.view(None);
    assert!(view.hand.is_none() && !view.hand_live);
    assert_eq!(view.hand_number, 1, "the hand count is kept");
    assert!(
        !table.tick(10 + 10 * t.hand_delay_ms, &t).changed,
        "nothing left to clear"
    );
}

#[test]
fn a_tick_before_next_due_changes_nothing() {
    let t = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    assert_eq!(table.next_due(&t), Some(0), "two funded players: deal now");
    // Time alone plays hands out: turns expire, hands end, leaving seats are
    // released, and a lone player waits. At every step a tick that is not
    // due must be a no-op, and a due one is allowed to act.
    let mut ticks_that_acted = 0;
    for step in 0..2_000u64 {
        let now = step * 137;
        // Players come back after timing out, and one leaves between hands.
        if step % 100 == 0 {
            for player in 1..=3 {
                let _ = table.join(id(player), 100, None);
            }
        }
        if step % 300 == 250 {
            let _ = table.leave(id(2), now);
        }
        let due = table.next_due(&t);
        let out = table.tick(now, &t);
        let acted = out.changed || !out.cash_outs.is_empty();
        if due.is_none_or(|d| d > now) {
            assert!(!acted, "step {step}: ticked at {now} before {due:?}");
        }
        ticks_that_acted += usize::from(acted);
    }
    assert!(
        ticks_that_acted > 20,
        "the scenario must exercise the table"
    );
    assert_eq!(CashTable::new(config(2)).unwrap().next_due(&t), None);
}

#[test]
fn the_next_deal_replaces_the_result_before_it_expires() {
    let t = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    table.tick(0, &t);
    let actor = table.actor().expect("actor");
    table.act(actor, Action::Fold, 10).unwrap();
    let out = table.tick(10 + t.hand_delay_ms, &t);
    assert!(out.dealt && table.hand_live());
    assert_eq!(table.view(None).hand_number, 2);
}

#[test]
fn a_showdown_stays_on_show_longer_than_a_hand_won_by_folding() {
    let t = TableTiming {
        showdown_delay_ms: 2_000,
        ..timing()
    };
    // Folded: dealt again after `hand_delay_ms`.
    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    table.tick(0, &t);
    let actor = table.actor().expect("actor");
    table.act(actor, Action::Fold, 10).unwrap();
    assert!(!table.ready_to_deal(10 + t.hand_delay_ms - 1, &t));
    assert!(table.ready_to_deal(10 + t.hand_delay_ms, &t));

    // Shoved and called: the result stays for `showdown_delay_ms`.
    // (A third player folds, so that two are still funded afterwards.)
    let mut table = table_with(3, &[(1, 100), (2, 100), (3, 100)]);
    table.tick(0, &t);
    for action in [Action::AllIn, Action::Call, Action::Fold] {
        if let Some(actor) = table.actor() {
            table.act(actor, action, 10).unwrap();
        }
    }
    let view = table.view(None).hand.expect("result");
    assert!(view.finished && view.showdown);
    assert_eq!(table.next_due(&t), Some(10 + 2_000));
    assert!(!table.tick(10 + t.hand_delay_ms, &t).dealt);
    assert!(table.view(None).hand.is_some(), "still on show");
    assert!(!table.ready_to_deal(10 + 1_999, &t));
    assert!(table.tick(10 + 2_000, &t).dealt);
}

#[test]
fn a_restored_table_shows_no_finished_hand() {
    let t = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    table.tick(0, &t);
    let actor = table.actor().expect("actor");
    table.act(actor, Action::Fold, 10).unwrap();
    let mut restored: CashTable =
        serde_json::from_str(&serde_json::to_string(&table).unwrap()).unwrap();
    restored.clear_finished_hand();
    assert!(restored.view(None).hand.is_none());
    assert_eq!(
        restored.last_hand(),
        table.last_hand(),
        "the history link survives"
    );
    // A live hand is never dropped.
    let mut live = table_with(3, &[(1, 100), (2, 100)]);
    live.tick(0, &t);
    live.clear_finished_hand();
    assert!(live.view(None).hand.is_some());
}

#[test]
fn finished_hands_are_queued_once_for_the_history() {
    let t = timing();
    let mut table = table_with(3, &[(1, 100), (2, 100)]);
    assert_eq!(table.last_hand(), None);
    table.tick(1_000, &t);
    assert!(
        table.take_completed().is_empty(),
        "a live hand is not complete"
    );
    let actor = table.actor().expect("actor");
    table.act(actor, Action::Fold, 1_200).unwrap();
    let done = table.take_completed();
    assert_eq!(done.len(), 1);
    let hand = &done[0];
    assert_eq!(table.last_hand(), Some(hand.id));
    assert_eq!((hand.number, hand.table), (1, None));
    assert_eq!((hand.started_at, hand.ended_at), (1_000, 1_200));
    assert_eq!(hand.players, [Some(id(1)), Some(id(2)), None]);
    assert_eq!(hand.record.actions.last().map(|a| a.at), Some(1_200));
    assert!(table.take_completed().is_empty(), "taken means gone");
    // Hand ids are unique, and what was taken is not part of a snapshot.
    table.tick(1_200 + t.hand_delay_ms, &t);
    let actor = table.actor().expect("actor");
    table.act(actor, Action::Fold, 2_000).unwrap();
    let json = serde_json::to_string(&table).unwrap();
    assert!(!json.contains("completed"));
    let second = table.take_completed();
    assert_ne!(second[0].id, hand.id);
    assert_eq!(second[0].number, 2);
}

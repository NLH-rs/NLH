use super::*;

#[test]
fn action_wire_format_is_strict() {
    let ok = |json: &str| serde_json::from_str::<Action>(json).ok();
    assert_eq!(ok(r#"{"type":"fold"}"#), Some(Action::Fold));
    assert_eq!(ok(r#"{"type":"check"}"#), Some(Action::Check));
    assert_eq!(ok(r#"{"type":"call"}"#), Some(Action::Call));
    assert_eq!(ok(r#"{"type":"all_in"}"#), Some(Action::AllIn));
    assert_eq!(
        ok(r#"{"to":40,"type":"raise"}"#),
        Some(Action::Raise { to: 40 })
    );
    for bad in [
        r#"{"type":"fold","x":1}"#,
        r#"{"type":"all_in","extra":null}"#,
        r#"{"type":"call","to":5}"#,
        r#"{"type":"raise"}"#,
        r#"{"type":"raise","to":-1}"#,
        r#"{"type":"raise","to":"5"}"#,
        r#"{"type":"raise","to":5,"x":1}"#,
        r#"{"type":"bet","to":5}"#,
        r#"{"to":5}"#,
        r#""fold""#,
    ] {
        assert!(ok(bad).is_none(), "{bad} must be rejected");
    }
    // The serialized form round-trips.
    for action in [Action::Fold, Action::AllIn, Action::Raise { to: 7 }] {
        let json = serde_json::to_string(&action).unwrap();
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), action);
    }
}

fn hand(stacks: &[u64], button: usize) -> Hand {
    with_deck_prefix(stacks, button, &[])
}

fn with_deck_prefix(stacks: &[u64], button: usize, prefix: &[u8]) -> Hand {
    let deck: Vec<_> = prefix
        .iter()
        .copied()
        .chain((0..52).filter(|card| !prefix.contains(card)))
        .collect();
    Hand::deal(stacks, button, 5, 10, deck.try_into().unwrap()).unwrap()
}

fn play(hand: &mut Hand, actions: &[(usize, Action)]) {
    for (seat, action) in actions {
        assert_eq!(hand.actor(), Some(*seat));
        hand.act(*seat, action.clone()).unwrap();
    }
}

#[test]
fn heads_up_positions_and_deal_skip_empty_seats() {
    let mut h = hand(&[100, 0, 100, 0], 2);
    let view = h.view(Some(2));
    assert_eq!((view.small_blind_seat, view.big_blind_seat), (2, 0));
    assert_eq!(view.players[2].hole_cards, Some([1, 3]));
    assert_eq!(h.view(Some(0)).players[0].hole_cards, Some([0, 2]));
    assert_eq!(view.players[0].hole_cards, None);
    assert!(!view.players[1].occupied);
    assert!(h.act(0, Action::Check).is_err());
    play(&mut h, &[(2, Action::Call)]);
    assert_eq!(h.view(None).street, Street::Preflop);
    assert_eq!(h.view(None).legal.unwrap().min_raise_to, Some(20));
    play(&mut h, &[(0, Action::Check)]);
    assert_eq!(h.actor(), Some(0));
    assert_eq!(h.view(None).board, [5, 6, 7]);
    for _ in 0..3 {
        play(&mut h, &[(0, Action::Check), (2, Action::Check)]);
    }
    let view = h.view(None);
    assert!(view.finished && view.showdown);
    assert_eq!(view.board, [5, 6, 7, 9, 11]);
}

#[test]
fn short_big_blind_uses_nominal_price_only_with_multiple_bettors() {
    let mut h = hand(&[100, 100, 7], 0);
    let view = h.view(None);
    assert_eq!(view.pot, 12);
    assert_eq!(view.current_bet, 10);
    assert_eq!(view.legal.unwrap().min_raise_to, Some(20));
    play(&mut h, &[(0, Action::Call), (1, Action::Call)]);
    assert_eq!(h.view(None).pot, 27);
    assert_eq!(h.actor(), Some(1));
    assert_eq!(h.view(None).street, Street::Flop);

    let mut h = hand(&[100, 7], 0);
    let legal = h.view(None).legal.unwrap();
    assert_eq!(legal.to_call, 2);
    assert_eq!(legal.all_in_to, None);
    assert!(h.act(0, Action::AllIn).is_err());
    play(&mut h, &[(0, Action::Call)]);
    assert!(h.is_finished());
    assert_eq!(h.view(None).payouts.iter().sum::<u64>(), 14);

    let h = hand(&[100, 5], 0);
    assert!(h.is_finished());
    assert_eq!(h.actor(), None);
    assert_eq!(h.view(None).board.len(), 5);
}

#[test]
fn both_short_blinds_remain_live_when_the_bring_in_drops_after_a_fold() {
    let mut h = with_deck_prefix(
        &[100, 3, 7, 100],
        0,
        // The short small blind has aces, the short big blind kings,
        // and the button tens. The board does not improve those pairs.
        &[12, 11, 6, 8, 25, 24, 19, 21, 0, 1, 17, 33, 2, 44, 3, 48],
    );
    let view = h.view(None);
    assert_eq!(view.current_bet, 10);
    assert_eq!(view.pot, 10);
    assert!(view.players[1].all_in && view.players[2].all_in);
    play(&mut h, &[(3, Action::Fold)]);
    let view = h.view(None);
    assert_eq!(view.current_bet, 7);
    let legal = view.legal.unwrap();
    assert_eq!(legal.to_call, 7);
    assert!(legal.min_raise_to.is_none() && legal.all_in_to.is_none());

    let mut folded = h.clone();
    play(&mut folded, &[(0, Action::Fold)]);
    let view = folded.view(None);
    assert!(view.finished && view.showdown);
    assert_eq!(view.payouts, [0, 6, 0, 0]);
    assert_eq!(view.returns.len(), 1);
    let returned = &view.returns[0];
    assert_eq!(
        (returned.street, returned.seat, returned.amount),
        (Street::Preflop, 2, 4)
    );
    assert_eq!(folded.stacks(), [100, 6, 4, 100]);

    play(&mut h, &[(0, Action::Call)]);
    let view = h.view(None);
    assert!(view.finished && view.showdown);
    assert!(view.returns.is_empty());
    assert_eq!(view.pots.len(), 2);
    assert_eq!(
        (view.pots[0].amount, view.pots[0].eligible.as_slice()),
        (9, &[1, 2, 0][..])
    );
    assert_eq!(
        (view.pots[1].amount, view.pots[1].eligible.as_slice()),
        (8, &[2, 0][..])
    );
    assert_eq!(view.payouts, [0, 9, 8, 0]);
    assert_eq!(h.stacks(), [93, 9, 8, 100]);
}

#[test]
fn an_entry_blind_is_live_and_keeps_the_option_to_raise() {
    let deck = std::array::from_fn(|card| card as u8);
    // Seat 0 is the button; seats 2 (the big blind) and 4 are entering.
    let mut hand = Hand::deal_raked(&[100; 5], 0, 5, 10, Rake::NONE, deck, &[2, 4], 0).unwrap();
    let posts: Vec<_> = hand
        .record_for_test()
        .iter()
        .map(|a| (a.seat, a.kind, a.amount, a.pot))
        .collect();
    assert_eq!(
        posts,
        [
            (1, LoggedKind::SmallBlind, 5, 5),
            (2, LoggedKind::BigBlind, 10, 15),
            (4, LoggedKind::BigBlind, 10, 25),
        ]
    );
    play(&mut hand, &[(3, Action::Call)]);
    let legal = hand.view(None).legal.unwrap();
    assert_eq!(hand.actor(), Some(4));
    assert!(legal.can_check && legal.min_raise_to == Some(20));
    play(
        &mut hand,
        &[
            (4, Action::Check),
            (0, Action::Fold),
            (1, Action::Call),
            (2, Action::Check),
        ],
    );
    assert_eq!(hand.view(None).street, Street::Flop);
    assert_eq!(hand.pot(), 40);
}

#[test]
fn cumulative_short_raises_reopen_only_for_players_facing_a_full_increment() {
    let mut h = hand(&[190, 1000, 1000, 1000, 145, 1000], 0);
    play(
        &mut h,
        &[
            (3, Action::Raise { to: 100 }),
            (4, Action::AllIn),
            (5, Action::Call),
            (0, Action::AllIn),
            (1, Action::Fold),
            (2, Action::Fold),
        ],
    );
    assert_eq!(h.actor(), Some(3));
    assert_eq!(h.view(None).legal.unwrap().min_raise_to, Some(280));
    assert!(h.act(3, Action::Raise { to: 279 }).is_err());
    let mut raised = h.clone();
    play(&mut raised, &[(3, Action::Raise { to: 280 })]);
    assert_eq!(raised.view(None).legal.unwrap().min_raise_to, Some(370));

    play(&mut h, &[(3, Action::Call)]);
    assert_eq!(h.actor(), Some(5));
    let legal = h.view(None).legal.unwrap();
    assert_eq!(legal.to_call, 45);
    assert_eq!(legal.min_raise_to, None);
    assert_eq!(legal.all_in_to, None);
    assert!(h.act(5, Action::AllIn).is_err());
    play(&mut h, &[(5, Action::Call)]);
    assert_eq!(h.view(None).street, Street::Flop);
}

#[test]
fn short_opening_all_in_preserves_full_bet_size_and_does_not_reopen_check() {
    let mut h = hand(&[100, 100, 13, 100], 0);
    play(
        &mut h,
        &[
            (3, Action::Call),
            (0, Action::Call),
            (1, Action::Call),
            (2, Action::Check),
            (1, Action::Check),
            (2, Action::Raise { to: 3 }),
        ],
    );
    assert_eq!(h.view(None).legal.unwrap().min_raise_to, Some(13));
    play(&mut h, &[(3, Action::Call), (0, Action::Call)]);
    assert_eq!(h.actor(), Some(1));
    assert_eq!(h.view(None).legal.unwrap().min_raise_to, None);
    assert!(h.act(1, Action::Raise { to: 13 }).is_err());
    play(&mut h, &[(1, Action::Call)]);
    assert_eq!(h.view(None).street, Street::Turn);
}

#[test]
fn folds_return_uncalled_blind_and_do_not_reveal_the_winner() {
    let mut h = hand(&[100; 3], 0);
    play(&mut h, &[(0, Action::Fold), (1, Action::Fold)]);
    let view = h.view(None);
    assert!(view.finished && !view.showdown);
    assert!(view.board.is_empty());
    assert_eq!(view.payouts, [0, 0, 10]);
    assert_eq!(view.returns.len(), 1);
    assert_eq!((view.returns[0].seat, view.returns[0].amount), (2, 5));
    assert_eq!(h.stacks(), [100, 95, 105]);
    assert!(view.players.iter().all(|p| p.hole_cards.is_none()));
    assert!(h.view(Some(2)).players[2].hole_cards.is_some());
    assert!(h.act(2, Action::Check).is_err());
}

#[test]
fn all_ins_return_the_excess_and_run_out_main_and_side_pots() {
    let mut h = hand(&[300, 100, 50], 0);
    play(
        &mut h,
        &[(0, Action::AllIn), (1, Action::AllIn), (2, Action::Call)],
    );
    let view = h.view(None);
    assert!(view.finished && view.showdown);
    assert_eq!(view.board.len(), 5);
    assert_eq!(view.returns.len(), 1);
    assert_eq!((view.returns[0].seat, view.returns[0].amount), (0, 200));
    assert_eq!(view.pots.len(), 2);
    assert_eq!(view.pots[0].amount, 150);
    assert_eq!(view.pots[1].amount, 100);
    assert_eq!(view.pots[1].eligible, [1, 0]);
    assert_eq!(view.payouts.iter().sum::<u64>(), 250);
    assert_eq!(h.stacks().iter().sum::<u64>(), 450);
}

#[test]
fn folded_chips_fund_side_pot_and_odd_chip_goes_left_of_button() {
    let mut h = with_deck_prefix(
        &[50, 200, 200, 200],
        1,
        // AA for the short stack, KQ for two seats, and a dry board.
        &[24, 28, 51, 37, 23, 29, 25, 36, 1, 0, 44, 33, 2, 9, 3, 14],
    );
    play(
        &mut h,
        &[
            (0, Action::Call),
            (1, Action::Call),
            (2, Action::Call),
            (3, Action::Check),
            (2, Action::Raise { to: 91 }),
            (3, Action::Call),
            (0, Action::Call),
            (1, Action::Call),
            (2, Action::Check),
            (3, Action::Fold),
            (1, Action::Check),
            (2, Action::Check),
            (1, Action::Check),
        ],
    );
    let view = h.view(None);
    assert!(view.finished && view.showdown);
    assert_eq!(view.pots.len(), 2);
    assert_eq!(winner_seats(&view.pots[1]), [2, 1]);
    assert_eq!(view.payouts, [200, 76, 77, 0]);
    assert_eq!(h.stacks(), [200, 175, 176, 99]);
    assert!(view.players[..3].iter().all(|p| p.hole_cards.is_some()));
    assert_eq!(view.players[3].hole_cards, None);
    assert!(h.view(Some(3)).players[3].hole_cards.is_some());

    // Every seat that showed carries its category and its five cards, which
    // are cards of its hole and the board; the folded seat carries none.
    for seat in 0..3 {
        let player = &view.players[seat];
        let (made, best) = (player.hand.expect("shown"), player.best.expect("shown"));
        let [a, b] = player.hole_cards.expect("tabled");
        let pool: Vec<u8> = [a, b].into_iter().chain(view.board.clone()).collect();
        assert!(best.iter().all(|c| pool.contains(c)), "seat {seat}");
        assert_eq!(
            h.made_by(seat).map(|m| (m.category, m.best)),
            Some((made, best))
        );
    }
    assert_eq!((view.players[3].hand, view.players[3].best), (None, None));
    // Winners name what they won with, and the pots add up to the payouts.
    for pot in &view.pots {
        assert_eq!(
            pot.winners.iter().map(|w| w.amount).sum::<u64>(),
            pot.amount
        );
        for w in &pot.winners {
            let player = &view.players[w.seat];
            assert_eq!((w.hand, w.best), (player.hand, player.best));
        }
    }
}

#[test]
fn a_hand_won_without_showdown_shows_no_hands() {
    let mut h = hand(&[100, 100, 100], 0);
    play(&mut h, &[(0, Action::Fold), (1, Action::Fold)]);
    let view = h.view(None);
    assert!(view.finished && !view.showdown);
    assert!(
        view.players
            .iter()
            .all(|p| p.hand.is_none() && p.best.is_none())
    );
    assert!(
        view.pots
            .iter()
            .flat_map(|p| &p.winners)
            .all(|w| w.hand.is_none() && w.best.is_none())
    );
    assert_eq!(h.outcome(), (false, view.pots.len()));
}

#[test]
fn folded_only_contribution_thresholds_do_not_create_extra_odd_chips() {
    let mut h = hand(&[100; 5], 0);
    h.board = vec![8, 9, 10, 11, 12]; // A royal flush plays for both contenders.
    for (seat, amount) in [100, 100, 3, 6, 9].into_iter().enumerate() {
        let player = &mut h.players[seat];
        player.hole = Some([13 + seat as u8, 26 + seat as u8]);
        player.stack = 100 - amount;
        player.committed = amount;
        player.folded = seat >= 2;
    }
    h.settle(true);
    let view = h.view(None);
    assert_eq!(view.pots.len(), 1);
    assert_eq!(view.payouts, [109, 109, 0, 0, 0]);
}

#[test]
fn seeded_hands_conserve_chips_and_settle_each_pot() {
    let mut seed = 0x41d6_7ae3_u32;
    let mut sample = |bound: u64| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        u64::from(seed >> 8) % bound
    };
    for case in 0..1_000 {
        let seats = 2 + sample(8) as usize;
        let mut stacks: Vec<_> = (0..seats)
            .map(|_| if sample(5) == 0 { 0 } else { 1 + sample(99) })
            .collect();
        let button = sample(seats as u64) as usize;
        stacks[button] = 1 + sample(99);
        if stacks.iter().filter(|&&stack| stack > 0).count() == 1 {
            stacks[(button + 1) % seats] = 1 + sample(99);
        }
        // Alternate deep tables with ones where even the blinds may be all-in.
        let bb = 1 + sample(if case % 2 == 0 { 12 } else { 200 });
        let sb = 1 + sample(bb);
        let context = format!("case={case} stacks={stacks:?} button={button} blinds={sb}/{bb}");
        let total = stacks.iter().sum::<u64>();
        let mut deck = std::array::from_fn(|card| card as u8);
        for i in (1..deck.len()).rev() {
            deck.swap(i, sample(i as u64 + 1) as usize);
        }
        let mut h = Hand::deal(&stacks, button, sb, bb, deck).unwrap();

        for step in 0..256 {
            let view = h.view(None);
            assert_eq!(h.stack_iter().sum::<u64>() + view.pot, total, "{context}");
            for p in &view.players {
                assert!(p.street_bet <= p.committed, "{context}");
                assert_eq!(
                    p.stack + p.committed,
                    stacks[p.seat] + view.payouts[p.seat],
                    "{context}"
                );
            }
            if view.finished {
                assert!(view.actor.is_none() && view.legal.is_none(), "{context}");
                assert_settlement(&view, &context);
                break;
            }
            assert!(step < 255, "hand did not terminate: {context}");
            let seat = view.actor.unwrap_or_else(|| panic!("no actor: {context}"));
            let player = &view.players[seat];
            assert!(
                player.occupied && !player.folded && player.stack > 0,
                "{context}"
            );
            let legal = view.legal.unwrap();
            let action = match (sample(10), legal.min_raise_to, legal.max_raise_to) {
                (0, _, _) if legal.can_fold => Action::Fold,
                (1, _, _) if legal.all_in_to.is_some() => Action::AllIn,
                (2, Some(to), _) | (3, _, Some(to)) => Action::Raise { to },
                _ if legal.can_check => Action::Check,
                _ => {
                    assert!(legal.can_call, "{context}");
                    Action::Call
                }
            };
            h.act(seat, action.clone()).unwrap_or_else(|err| {
                panic!("legal {action:?} for seat {seat} rejected: {err}; {context}")
            });
        }
    }
}

fn winner_seats(pot: &PotResult) -> Vec<usize> {
    pot.winners.iter().map(|w| w.seat).collect()
}

fn assert_settlement(view: &HandView, context: &str) {
    // Count each chip depth independently, including dead money, then
    // combine depths whose contenders are identical.
    let max = view.players.iter().map(|p| p.committed).max().unwrap();
    let mut expected: Vec<(u64, Vec<usize>)> = Vec::new();
    let seats = view.players.len();
    for depth in 1..=max {
        let paid: Vec<_> = view
            .players
            .iter()
            .filter(|p| p.committed >= depth)
            .collect();
        let mut contenders: Vec<_> = paid.iter().filter(|p| !p.folded).map(|p| p.seat).collect();
        assert!(
            !contenders.is_empty(),
            "orphaned chips at depth {depth}: {context}"
        );
        contenders.sort_unstable_by_key(|&seat| (seat + seats - view.button - 1) % seats);
        if let Some((amount, _)) = expected
            .last_mut()
            .filter(|(_, seats)| *seats == contenders)
        {
            *amount += paid.len() as u64;
        } else {
            expected.push((paid.len() as u64, contenders));
        }
    }
    assert_eq!(view.pots.len(), expected.len(), "{context}");
    let mut payouts = vec![0; seats];
    for (pot, (amount, contenders)) in view.pots.iter().zip(expected) {
        assert_eq!(pot.amount, amount, "{context}");
        assert_eq!(pot.eligible, contenders, "{context}");
        assert!(!pot.winners.is_empty(), "{context}");
        let seats_won = winner_seats(pot);
        let mut winners = seats_won.iter();
        let mut next = winners.next();
        for seat in &contenders {
            if next == Some(seat) {
                next = winners.next();
            }
        }
        assert!(
            next.is_none(),
            "winners not in eligible-seat order: {context}"
        );
        for (i, winner) in pot.winners.iter().enumerate() {
            assert_eq!(
                winner.amount,
                amount / pot.winners.len() as u64
                    + u64::from((i as u64) < amount % pot.winners.len() as u64),
                "{context}"
            );
            payouts[winner.seat] += winner.amount;
        }
    }
    assert_eq!(view.payouts, payouts, "{context}");
}

#[test]
fn validates_table_and_handles_large_blinds_without_overflow() {
    assert!(Hand::new(&[10], 0, 1, 2).is_err());
    assert!(Hand::new(&[10; 10], 0, 1, 2).is_err());
    assert!(Hand::new(&[0, 10, 10], 0, 1, 2).is_err());
    assert!(Hand::new(&[10, 10], 0, 2, 1).is_err());
    assert!(Hand::new(&[u64::MAX, 1], 0, 1, 2).is_err());
    let mut h = Hand::deal(
        &[1, 2, 10],
        0,
        1,
        u64::MAX,
        std::array::from_fn(|i| i as u8),
    )
    .unwrap();
    let view = h.view(None);
    assert_eq!(view.current_bet, u64::MAX);
    assert_eq!(view.legal.unwrap().min_raise_to, None);
    play(&mut h, &[(0, Action::Call), (1, Action::Call)]);
    assert_eq!(h.stacks().iter().sum::<u64>(), 13);
}

// ---- rake -----------------------------------------------------------

fn rake(bps: u16, cap: u64, no_flop_no_drop: bool) -> Rake {
    Rake {
        bps,
        cap,
        no_flop_no_drop,
    }
}

/// A hand dealt with `rake` and the given deck prefix.
fn raked(stacks: &[u64], button: usize, rake: Rake, prefix: &[u8]) -> Hand {
    let deck: Vec<_> = prefix
        .iter()
        .copied()
        .chain((0..52).filter(|card| !prefix.contains(card)))
        .collect();
    Hand::deal_raked(
        stacks,
        button,
        5,
        10,
        rake,
        deck.try_into().unwrap(),
        &[],
        0,
    )
    .unwrap()
}

#[test]
fn rake_math_floors_caps_and_skips_the_preflop() {
    let policy = rake(500, 0, true);
    assert_eq!(policy.compute(200, true), 10);
    assert_eq!(policy.compute(39, true), 1, "floor(39 * 5%)");
    assert_eq!(policy.compute(19, true), 0, "floor(19 * 5%)");
    assert_eq!(policy.compute(0, true), 0);
    assert_eq!(policy.compute(200, false), 0, "no flop, no drop");
    assert_eq!(rake(500, 0, false).compute(200, false), 10);
    // The cap limits the rake; zero means uncapped.
    assert_eq!(rake(500, 6, true).compute(200, true), 6);
    assert_eq!(rake(500, 10, true).compute(200, true), 10);
    assert_eq!(rake(500, 11, true).compute(200, true), 10);
    // No overflow with the largest pot, and 100% takes everything.
    assert_eq!(rake(10_000, 0, false).compute(u64::MAX, true), u64::MAX);
    assert_eq!(
        rake(9_999, 0, false).compute(u64::MAX, true),
        (u128::from(u64::MAX) * 9_999 / 10_000) as u64
    );
    assert_eq!(Rake::NONE.compute(1_000, true), 0);
    assert!(rake(10_001, 0, false).validate().is_err());
    assert!(rake(10_000, u64::MAX, false).validate().is_err());
    assert!(rake(0, 0, false).validate().is_ok());
    assert!(Hand::with_rake(&[100, 100], 0, 5, 10, rake(10_001, 0, true)).is_err());
}

#[test]
fn nothing_is_raked_when_the_hand_ends_before_the_flop() {
    let mut h = raked(&[100, 100], 0, rake(500, 0, true), &[]);
    play(&mut h, &[(0, Action::Fold)]);
    let view = h.view(None);
    assert!(view.finished && !view.showdown);
    assert_eq!((view.rake, h.rake()), (0, 0));
    assert_eq!(h.stacks(), [95, 105]);
    assert_eq!(h.total_chips(), 200);

    // The same fold is raked when the policy has no_flop_no_drop off.
    let mut h = raked(&[100, 100], 0, rake(500, 0, false), &[]);
    play(&mut h, &[(0, Action::Fold)]);
    assert_eq!(h.rake(), 0, "floor(15 * 5%) = 0 on a 15 chip pot");
    let mut h = raked(&[1000, 1000], 0, rake(500, 0, false), &[]);
    play(&mut h, &[(0, Action::Raise { to: 300 }), (1, Action::Fold)]);
    assert_eq!(h.rake(), 1, "floor(20 * 5%): the uncalled 290 is not raked");
    assert_eq!(h.stacks().iter().sum::<u64>() + h.rake(), 2000);
}

#[test]
fn a_hand_that_reaches_the_flop_is_raked_even_if_it_ends_there() {
    let mut h = raked(&[1000, 1000], 0, rake(500, 0, true), &[]);
    play(&mut h, &[(0, Action::Raise { to: 100 }), (1, Action::Call)]);
    assert_eq!(h.view(None).street, Street::Flop);
    play(&mut h, &[(1, Action::Raise { to: 100 }), (0, Action::Fold)]);
    let view = h.view(None);
    assert!(view.finished && !view.showdown && view.board.len() == 3);
    // 100 + 100 went in preflop; the flop bet was never called.
    assert_eq!(view.rake, 10);
    assert_eq!(view.pots[0].rake, 10);
    assert_eq!(view.pots[0].amount, 190);
    assert_eq!(view.payouts, [0, 190]);
    assert_eq!(h.total_chips(), 2000);
    assert_eq!(h.stacks().iter().sum::<u64>() + h.rake(), 2000);
}

#[test]
fn all_in_before_the_flop_is_raked_after_the_runout() {
    let mut h = raked(&[100, 100], 0, rake(500, 0, true), &[]);
    play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
    let view = h.view(None);
    assert!(view.showdown && view.board.len() == 5);
    assert_eq!(view.rake, 10);
    assert_eq!(view.pots.iter().map(|p| p.amount).sum::<u64>(), 190);
    assert_eq!(h.stacks().iter().sum::<u64>(), 190);
    assert_eq!(h.total_chips(), 200);
}

#[test]
fn the_cap_limits_the_rake() {
    let mut h = raked(&[100, 100], 0, rake(1000, 7, true), &[]);
    play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
    assert_eq!(h.rake(), 7, "10% of 200 is 20, capped at 7");
    assert_eq!(h.stacks().iter().sum::<u64>(), 193);
}

#[test]
fn rake_comes_out_of_the_main_pot_first() {
    // Three all-ins: main pot 3 x 50 = 150, side pot 2 x 50 = 100.
    let play_out = |policy: Rake| {
        let mut h = raked(&[50, 100, 100], 0, policy, &[]);
        let actor = h.actor().unwrap();
        h.act(actor, Action::AllIn).unwrap();
        while let Some(seat) = h.actor() {
            h.act(seat, Action::AllIn).unwrap_or_else(|_| {
                h.act(seat, Action::Call).unwrap();
            });
        }
        h.view(None)
    };
    let view = play_out(Rake::NONE);
    assert_eq!(
        view.pots.iter().map(|p| p.amount).collect::<Vec<_>>(),
        [150, 100]
    );
    let view = play_out(rake(500, 0, true));
    assert_eq!(view.rake, 12, "floor(250 * 5%)");
    assert_eq!(
        view.pots
            .iter()
            .map(|p| (p.amount, p.rake))
            .collect::<Vec<_>>(),
        [(138, 12), (100, 0)],
        "the main pot pays the rake while it can"
    );
    // A rake larger than the main pot spills into the next pot.
    let view = play_out(rake(10_000, 0, true));
    assert_eq!(view.rake, 250);
    assert_eq!(
        view.pots
            .iter()
            .map(|p| (p.amount, p.rake))
            .collect::<Vec<_>>(),
        [(0, 150), (0, 100)]
    );
    assert!(view.payouts.iter().all(|&p| p == 0));
    let view = play_out(rake(8_000, 0, true));
    assert_eq!(view.rake, 200);
    assert_eq!(
        view.pots
            .iter()
            .map(|p| (p.amount, p.rake))
            .collect::<Vec<_>>(),
        [(0, 150), (50, 50)]
    );
    assert_eq!(view.payouts.iter().sum::<u64>(), 50);
}

#[test]
fn the_odd_chip_follows_the_post_rake_amount() {
    // Both players play the board (a spade royal flush), so every pot is split.
    let prefix = [13, 14, 26, 27, 0, 8, 9, 10, 1, 11, 2, 12];
    let tie = |policy: Rake| {
        let mut h = raked(&[100, 100], 0, policy, &prefix);
        play(&mut h, &[(0, Action::Call), (1, Action::Check)]);
        for _ in 0..3 {
            play(&mut h, &[(1, Action::Check), (0, Action::Check)]);
        }
        h.view(None)
    };
    let view = tie(Rake::NONE);
    assert_eq!(view.payouts, [10, 10], "20 chips split evenly");
    // 5% of 20 is 1: 19 chips remain and the extra chip goes to the first
    // winner left of the button (seat 1; the button is seat 0).
    let view = tie(rake(500, 0, true));
    assert_eq!((view.rake, view.pots[0].amount), (1, 19));
    assert_eq!(winner_seats(&view.pots[0]), [1, 0]);
    assert_eq!(view.payouts, [9, 10]);
}

#[test]
fn rake_is_part_of_the_snapshot() {
    let mut h = raked(&[100, 100], 0, rake(500, 0, true), &[]);
    play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
    let json = serde_json::to_string(&h).unwrap();
    let back: Hand = serde_json::from_str(&json).unwrap();
    assert_eq!(back.rake(), 10);
    assert_eq!(back.total_chips(), 200);
}

#[test]
fn random_raked_hands_conserve_chips() {
    let mut seed = 0x9e37_79b9_u32;
    let mut sample = |bound: u64| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        u64::from(seed >> 8) % bound
    };
    let mut raked_hands = 0;
    for case in 0..2_000 {
        let seats = 2 + sample(8) as usize;
        let mut stacks: Vec<_> = (0..seats)
            .map(|_| if sample(5) == 0 { 0 } else { 1 + sample(199) })
            .collect();
        let button = sample(seats as u64) as usize;
        stacks[button] = 1 + sample(199);
        if stacks.iter().filter(|&&stack| stack > 0).count() == 1 {
            stacks[(button + 1) % seats] = 1 + sample(199);
        }
        let bb = 1 + sample(10);
        let sb = 1 + sample(bb);
        let policy = Rake {
            bps: [0, 1, 250, 500, 1_000, 5_000, 10_000][sample(7) as usize],
            cap: [0, 1, 3, 20][sample(4) as usize],
            no_flop_no_drop: sample(2) == 0,
        };
        let context = format!("case={case} stacks={stacks:?} blinds={sb}/{bb} {policy:?}");
        let total = stacks.iter().sum::<u64>();
        let mut deck = std::array::from_fn(|card| card as u8);
        for i in (1..deck.len()).rev() {
            deck.swap(i, sample(i as u64 + 1) as usize);
        }
        let mut h = Hand::deal_raked(&stacks, button, sb, bb, policy, deck, &[], 0).unwrap();
        for _ in 0..256 {
            // Stacks + pots + rake taken always equal the chips dealt in.
            assert_eq!(h.total_chips(), total, "{context}");
            assert_eq!(h.chips_held() + h.rake(), total, "{context}");
            let Some(seat) = h.actor() else { break };
            let legal = h.view(None).legal.unwrap();
            let action = match (sample(10), legal.min_raise_to, legal.max_raise_to) {
                (0, _, _) if legal.can_fold => Action::Fold,
                (1, _, _) if legal.all_in_to.is_some() => Action::AllIn,
                (2, Some(to), _) | (3, _, Some(to)) => Action::Raise { to },
                _ if legal.can_check => Action::Check,
                _ => Action::Call,
            };
            h.act(seat, action).unwrap();
        }
        let view = h.view(None);
        assert!(view.finished, "{context}");
        assert_eq!(h.stack_iter().sum::<u64>() + h.rake(), total, "{context}");

        // The rake follows the policy applied to the settled pot.
        let settled: u64 = view.pots.iter().map(|p| p.amount + p.rake).sum();
        assert_eq!(
            view.rake,
            policy.compute(settled, !view.board.is_empty()),
            "{context}"
        );
        assert_eq!(
            view.rake,
            view.pots.iter().map(|p| p.rake).sum::<u64>(),
            "{context}"
        );
        raked_hands += u32::from(view.rake > 0);
        // Winners are paid exactly what is left after the rake.
        assert_eq!(
            view.payouts.iter().sum::<u64>(),
            settled - view.rake,
            "{context}"
        );
        // Main pot first: a pot only pays rake when every earlier pot is empty.
        let mut drained = true;
        for pot in &view.pots {
            assert!(drained || pot.rake == 0, "{context}");
            drained &= pot.amount == 0;
        }
        if policy.no_flop_no_drop && view.board.is_empty() {
            assert_eq!(view.rake, 0, "{context}");
        }
        if policy.cap > 0 {
            assert!(view.rake <= policy.cap, "{context}");
        }
    }
    assert!(raked_hands > 200, "the generator must exercise the rake");
}

#[test]
fn the_action_log_replays_the_betting() {
    let mut h = hand(&[100, 100], 0);
    assert!(h.record().is_none(), "a live hand has no record");
    play(
        &mut h,
        &[
            (0, Action::Call),
            (1, Action::Check),
            (1, Action::Raise { to: 20 }),
            (0, Action::Fold),
        ],
    );
    let record = h.record().expect("finished hands are recorded");
    let log: Vec<_> = record
        .actions
        .iter()
        .map(|a| (a.street, a.seat, a.kind, a.amount, a.to, a.pot))
        .collect();
    use LoggedKind::*;
    use Street::*;
    assert_eq!(
        log,
        [
            (Preflop, 0, SmallBlind, 5, 5, 5),
            (Preflop, 1, BigBlind, 10, 10, 15),
            (Preflop, 0, Call, 5, 10, 20),
            (Preflop, 1, Check, 0, 10, 20),
            (Flop, 1, Bet, 20, 20, 40),
            (Flop, 0, Fold, 0, 0, 40),
        ]
    );
    assert_eq!(record.board.len(), 3);
    assert_eq!(
        (record.button, record.small_blind, record.big_blind),
        (0, 5, 10)
    );
    assert_eq!(record.returns.len(), 1, "the unmatched 20 went back");
    assert!(!record.showdown && record.seats.iter().all(|s| !s.shown));
    assert_eq!(
        record.seats.iter().map(|s| s.stack).collect::<Vec<_>>(),
        [100, 100]
    );
    // The winner of an uncontested pot shows no hand category.
    assert_eq!(
        record.pots,
        [RecordedPot {
            amount: 20,
            winners: vec![PotWinner {
                seat: 1,
                amount: 20,
                hand: None,
                best: None,
            }]
        }]
    );
}

#[test]
fn timed_actions_are_stamped_and_raises_are_told_from_bets() {
    let deck: Vec<u8> = (0..52).collect();
    let mut h = Hand::deal_raked(
        &[100, 100, 100],
        0,
        5,
        10,
        Rake::NONE,
        deck.try_into().unwrap(),
        &[],
        7,
    )
    .unwrap();
    assert_eq!(h.actor(), Some(0));
    h.act_at(0, Action::Raise { to: 30 }, 11).unwrap();
    h.act_at(1, Action::AllIn, 12).unwrap();
    assert_eq!(h.act_on_timeout_at(13), Some((2, Action::Fold)));
    let kinds: Vec<_> = h.record_for_test().iter().map(|a| (a.kind, a.at)).collect();
    use LoggedKind::*;
    assert_eq!(
        kinds,
        [
            (SmallBlind, 7),
            (BigBlind, 7),
            (Raise, 11),
            (AllIn, 12),
            (Fold, 13)
        ]
    );
    let log = h.record_for_test();
    assert!(log[..4].iter().all(|a| !a.timed_out));
    let manual = serde_json::to_value(&log[2]).unwrap();
    assert!(manual.get("timed_out").is_none());
    assert!(
        !serde_json::from_value::<LoggedAction>(manual)
            .unwrap()
            .timed_out
    );
    assert_eq!(serde_json::to_value(&log[4]).unwrap()["timed_out"], true);
}

#[test]
fn a_free_timeout_is_logged_as_an_automatic_check() {
    let mut h = with_deck_prefix(&[100, 100], 0, &[]);
    h.act(0, Action::Call).unwrap();
    assert_eq!(h.act_on_timeout_at(20), Some((1, Action::Check)));
    let action = h.record_for_test().last().unwrap();
    assert_eq!(
        (action.kind, action.street),
        (LoggedKind::Check, Street::Preflop)
    );
    assert!(action.timed_out);
}

#[test]
fn a_showdown_record_shows_cards_and_names_the_winning_hand() {
    // Seat 1 is dealt the royal flush in spades, seat 0 rags.
    let prefix = [51, 0, 50, 14, 20, 49, 48, 47, 21, 1, 22, 5];
    let mut h = with_deck_prefix(&[100, 100], 0, &prefix);
    play(&mut h, &[(0, Action::AllIn), (1, Action::Call)]);
    let record = h.record().expect("recorded");
    assert!(record.showdown);
    assert_eq!(record.board, [49, 48, 47, 1, 5]);
    let seats: Vec<_> = record
        .seats
        .iter()
        .map(|s| (s.seat, s.cards, s.shown))
        .collect();
    assert_eq!(seats, [(0, [0, 14], true), (1, [51, 50], true)]);
    assert_eq!(record.pots.len(), 1);
    let winner = &record.pots[0].winners[0];
    assert_eq!((winner.seat, winner.amount), (1, 200));
    assert_eq!(winner.hand, Some(HandCategory::StraightFlush));
    // What is kept never contains the undealt cards.
    let json = serde_json::to_string(&record).unwrap();
    assert!(!json.contains("deck") && !json.contains("next_card"));
    assert_eq!(serde_json::from_str::<HandRecord>(&json).unwrap(), record);
}

#[test]
fn a_hand_saved_before_the_log_existed_cannot_be_recorded() {
    let mut h = hand(&[100, 100], 0);
    play(&mut h, &[(0, Action::Fold)]);
    let mut json = serde_json::to_value(&h).unwrap();
    let fields = json.as_object_mut().unwrap();
    fields.remove("initial");
    fields.remove("log");
    let old: Hand = serde_json::from_value(json).unwrap();
    assert!(old.is_finished() && old.record().is_none());
}

#[test]
fn odd_chips_go_to_the_first_winners() {
    assert_eq!(
        (0..3).map(|i| share(10, 3, i)).collect::<Vec<_>>(),
        [4, 3, 3]
    );
    assert_eq!((0..2).map(|i| share(9, 2, i)).sum::<u64>(), 9);
}

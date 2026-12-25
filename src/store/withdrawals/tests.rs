use super::*;
use crate::{
    notify::{Subscriber, Topic},
    store::fixtures::*,
};

const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

fn funded() -> (crate::store::Store, String) {
    let s = store();
    let a = account(&s, "alice");
    fund(&s, &a.id, "eth", 50_000, "trf-1");
    (s, a.id)
}

#[test]
fn request_holds_chips_plus_fee_and_cancel_refunds() {
    let (s, a) = funded();
    let eth = asset("eth");
    let w = s
        .with_tx(|tx| {
            tx.request_withdrawal(&a, &eth, 2000, Some(DEST), &WithdrawalsConfig::off(), 5)
        })
        .expect("request");
    assert_eq!(
        (w.chips, w.fee, w.status),
        (2000, 10, WithdrawalStatus::Pending)
    );
    assert_eq!(w.amount, 2000 * 1_000_000_000_000);
    assert_eq!(w.address, DEST.to_lowercase());
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000 - 2010
    );
    let c = s
        .with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, 6))
        .expect("cancel");
    assert_eq!(c.status, WithdrawalStatus::Cancelled);
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000
    );
    assert!(matches!(
        s.with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, 7)),
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        s.with_tx(|tx| tx.cancel_withdrawal("other", &w.id, 7)),
        Err(StoreError::NotFound)
    ));
    let json = serde_json::to_value(&c).expect("json");
    assert_eq!(json["status"], "cancelled");
    assert!(json.get("raw_tx").is_none());
    assert_eq!(json["amount"], "2000000000000000");
}

#[test]
fn request_validation() {
    let (s, a) = funded();
    let eth = asset("eth");
    let req = |chips: u64, addr: Option<&str>| {
        s.with_tx(|tx| tx.request_withdrawal(&a, &eth, chips, addr, &WithdrawalsConfig::off(), 1))
    };
    assert!(matches!(req(999, Some(DEST)), Err(StoreError::Invalid(m)) if m.contains("between")));
    assert!(matches!(
        req(100_000_001, Some(DEST)),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(req(1000, None), Err(StoreError::Invalid(m)) if m.contains("no address")));
    assert!(matches!(
        req(1000, Some("0xnope")),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        req(1000, Some("0x0000000000000000000000000000000000000000")),
        Err(StoreError::Invalid(_))
    ));
    assert!(
        matches!(req(50_000, Some(DEST)), Err(StoreError::InsufficientFunds)),
        "fee does not fit"
    );
    assert!(matches!(
        s.with_tx(|tx| tx.request_withdrawal(
            &a,
            &asset("play"),
            1000,
            Some(DEST),
            &WithdrawalsConfig::off(),
            1
        )),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        s.with_tx(|tx| tx.request_withdrawal(
            "ghost",
            &eth,
            1000,
            Some(DEST),
            &WithdrawalsConfig::off(),
            1
        )),
        Err(StoreError::NotFound)
    ));
    // a saved payout address is the default
    s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), false, 1))
        .expect("settings");
    assert_eq!(
        req(1000, None).expect("default address").address,
        DEST.to_lowercase()
    );
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000 - 1010
    );
}

#[test]
fn status_machine_and_refund_on_failure() {
    let (s, a) = funded();
    let eth = asset("eth");
    let w = s
        .with_tx(|tx| {
            tx.request_withdrawal(&a, &eth, 1000, Some(DEST), &WithdrawalsConfig::off(), 1)
        })
        .expect("request");
    // cannot skip states
    assert!(matches!(
        s.with_tx(|tx| tx.mark_broadcast(&w.id, 2)),
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        s.with_tx(|tx| tx.mark_confirmed(&w.id, 1, 2)),
        Err(StoreError::Conflict(_))
    ));
    let nonce = s.with_tx(|tx| tx.reserve_nonce(31337, 0)).expect("nonce");
    s.with_tx(|tx| tx.mark_signed(&w.id, nonce, &[1, 2, 3], "0xabc", 2))
        .expect("signed");
    let signed = s
        .with_read(|tx| tx.withdrawal(&w.id))
        .expect("read")
        .expect("some");
    assert_eq!(
        (signed.status, signed.nonce, signed.raw_tx.as_deref()),
        (WithdrawalStatus::Signed, Some(0), Some("0x010203"))
    );
    assert!(matches!(
        s.with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, 3)),
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        s.with_tx(|tx| tx.mark_signed(&w.id, 9, &[9], "0xdef", 3)),
        Err(StoreError::Conflict(_))
    ));
    s.with_tx(|tx| tx.mark_broadcast(&w.id, 3))
        .expect("broadcast");
    let player = Subscriber::new();
    let topic = Topic::Account(a.parse().expect("id"));
    s.hub().subscribe(&player, topic.clone());
    s.with_tx(|tx| tx.mark_failed(&w.id, "reverted", 4))
        .expect("failed");
    assert_eq!(
        player.take_dirty(),
        [topic].into(),
        "the refund reaches an open client"
    );
    let f = s
        .with_read(|tx| tx.withdrawal(&w.id))
        .expect("read")
        .expect("some");
    assert_eq!(
        (f.status, f.error.as_deref()),
        (WithdrawalStatus::Failed, Some("reverted"))
    );
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000,
        "chips + fee refunded"
    );
    // terminal
    assert!(s.with_tx(|tx| tx.mark_confirmed(&w.id, 5, 5)).is_err());
    assert!(matches!(
        s.with_tx(|tx| tx.mark_failed(&w.id, "again", 5)),
        Err(StoreError::Conflict(_))
    ));
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000,
        "no double refund"
    );
}

#[test]
fn confirmed_keeps_the_hold_consumed() {
    let (s, a) = funded();
    let eth = asset("eth");
    let w = s
        .with_tx(|tx| {
            tx.request_withdrawal(&a, &eth, 1000, Some(DEST), &WithdrawalsConfig::off(), 1)
        })
        .expect("request");
    s.with_tx(|tx| {
        tx.mark_signed(&w.id, 0, &[1], "0xabc", 2)?;
        tx.mark_broadcast(&w.id, 2)?;
        tx.mark_confirmed(&w.id, 77, 3)
    })
    .expect("flow");
    let c = s
        .with_read(|tx| tx.withdrawal(&w.id))
        .expect("read")
        .expect("some");
    assert_eq!((c.status, c.block), (WithdrawalStatus::Confirmed, Some(77)));
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000 - 1010
    );
    assert_eq!(
        s.with_read(|tx| tx.count_withdrawals(WithdrawalStatus::Confirmed))
            .expect("n"),
        1
    );
}

#[test]
fn db_guards_terms_and_deletes() {
    let (s, a) = funded();
    let w = s
        .with_tx(|tx| {
            tx.request_withdrawal(
                &a,
                &asset("eth"),
                1000,
                Some(DEST),
                &WithdrawalsConfig::off(),
                1,
            )
        })
        .expect("request");
    for sql in [
        "UPDATE withdrawals SET chips = 1",
        "UPDATE withdrawals SET address = '0x'",
        "DELETE FROM withdrawals",
        "UPDATE withdrawals SET status = 'confirmed'",
    ] {
        assert!(
            s.with_tx(|tx| Ok(tx.conn().execute_cached(sql, [])?))
                .is_err(),
            "{sql}"
        );
    }
    let _ = w;
}

#[test]
fn nonce_reservation_uses_max_of_db_and_chain() {
    let s = store();
    assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 5)).expect("n"), 5);
    assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 0)).expect("n"), 6);
    assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 3)).expect("n"), 7);
    assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 20)).expect("n"), 20);
    // rollback releases the nonce
    let _ = s.with_tx(|tx| {
        tx.reserve_nonce(31337, 0)?;
        Err::<(), _>(StoreError::NotFound)
    });
    assert_eq!(s.with_tx(|tx| tx.reserve_nonce(31337, 0)).expect("n"), 21);
}

#[test]
fn fifo_and_in_flight_listing() {
    let (s, a) = funded();
    let eth = asset("eth");
    let ids: Vec<String> = (0..3)
        .map(|i| {
            s.with_tx(|tx| {
                tx.request_withdrawal(
                    &a,
                    &eth,
                    1000 + i,
                    Some(DEST),
                    &WithdrawalsConfig::off(),
                    1 + i,
                )
            })
            .expect("w")
            .id
        })
        .collect();
    let pending = s
        .with_read(|tx| tx.pending_withdrawals(31337, 2, 1_000_000))
        .expect("pending");
    assert_eq!(
        pending.iter().map(|w| w.id.clone()).collect::<Vec<_>>(),
        ids[..2]
    );
    s.with_tx(|tx| tx.mark_signed(&ids[0], 0, &[1], "0x01", 9))
        .expect("signed");
    let fl = s
        .with_read(|tx| tx.in_flight_withdrawals(31337))
        .expect("flight");
    assert_eq!(fl.len(), 1);
    let all = s.with_read(|tx| tx.list_withdrawals(&a, 10)).expect("list");
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].id, ids[2], "newest first");
    let signed = s
        .with_read(|tx| tx.list_withdrawals_by_status(Some(WithdrawalStatus::Signed), 10))
        .expect("by status");
    assert_eq!(signed.len(), 1);
}

#[test]
fn auto_withdrawal_rules() {
    let (s, a) = funded();
    let eth = asset("eth"); // min 1000, max 100_000_000, fee 10
    // off by default
    assert!(
        s.with_tx(|tx| tx.queue_auto_withdrawal(&a, &eth, 5000, &WithdrawalsConfig::off(), 1))
            .expect("off")
            .is_none()
    );
    s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), true, 1))
        .expect("on");
    // amount - fee < min => nothing
    assert!(
        s.with_tx(|tx| tx.queue_auto_withdrawal(&a, &eth, 1009, &WithdrawalsConfig::off(), 1))
            .expect("small")
            .is_none()
    );
    let w = s
        .with_tx(|tx| tx.queue_auto_withdrawal(&a, &eth, 1010, &WithdrawalsConfig::off(), 1))
        .expect("exact")
        .expect("queued");
    assert_eq!((w.chips, w.fee), (1000, 10));
    // play assets never auto-withdraw
    assert!(
        s.with_tx(|tx| tx.queue_auto_withdrawal(
            &a,
            &asset("play"),
            5000,
            &WithdrawalsConfig::off(),
            1
        ))
        .expect("play")
        .is_none()
    );
    // capped at max_withdrawal
    let mut capped = eth.clone();
    capped.max_withdrawal = 2000;
    let w = s
        .with_tx(|tx| tx.queue_auto_withdrawal(&a, &capped, 10_000, &WithdrawalsConfig::off(), 1))
        .expect("cap")
        .expect("queued");
    assert_eq!((w.chips, w.fee), (2000, 10));
}

fn locked_policy() -> WithdrawalsConfig {
    WithdrawalsConfig {
        playthrough_bps: 10_000,
        delay_secs: 0,
        new_address_delay_secs: 0,
    }
}

#[test]
fn a_fresh_deposit_is_locked_and_unlocks_in_proportion_to_play() {
    let (s, a) = funded(); // 50_000 chips deposited
    let eth = asset("eth");
    let policy = locked_policy();
    let ask =
        |chips: u64| s.with_tx(|tx| tx.request_withdrawal(&a, &eth, chips, Some(DEST), &policy, 5));
    // Deposit then immediately withdraw: refused with the numbers.
    assert!(matches!(
        ask(1000),
        Err(StoreError::WithdrawalLocked {
            max_chips: 0,
            locked: 50_000,
            to_play: 50_000
        })
    ));
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000,
        "a refused request holds nothing"
    );
    // 10_000 played through unlocks a fifth of the deposit.
    s.with_tx(|tx| tx.add_turnover(&a, "eth", 10_000, policy.playthrough_bps))
        .expect("play");
    let err = ask(10_000).expect_err("one chip too many");
    assert!(
        matches!(
            err,
            StoreError::WithdrawalLocked {
                max_chips: 9990,
                locked: 40_000,
                to_play: 40_000
            }
        ),
        "{err:?}"
    );
    let text = err.to_string();
    assert!(text.contains("9990") && text.contains("40000"), "{text}");
    let w = ask(9990).expect("exactly what is unlocked");
    assert_eq!(w.held(), 10_000);
    assert_eq!(
        s.with_read(|tx| tx.withdrawable(&a, "eth", policy.playthrough_bps))
            .expect("withdrawable"),
        0
    );
    // The lock off means no refusal at all.
    let free = s.with_tx(|tx| {
        tx.request_withdrawal(&a, &eth, 1000, Some(DEST), &WithdrawalsConfig::off(), 6)
    });
    assert!(free.is_ok());
}

#[test]
fn winnings_above_the_deposits_are_withdrawable_at_once() {
    let s = store();
    let (a, b) = (account(&s, "alice").id, account(&s, "bob").id);
    fund(&s, &a, "eth", 50_000, "trf-a");
    fund(&s, &b, "eth", 50_000, "trf-b");
    let policy = locked_policy();
    s.with_tx(|tx| {
        // Both sit down with 20_000, alice takes the pot.
        tx.game_debit(&a, "eth", "t1", 20_000, 2)?;
        tx.game_debit(&b, "eth", "t1", 20_000, 2)?;
        for p in [&a, &b] {
            tx.add_turnover(p, "eth", 20_000, policy.playthrough_bps)?;
        }
        tx.game_credit(&a, "eth", "t1", 40_000, 3)
    })
    .expect("hand");
    let w = |p: &str| {
        s.with_read(|tx| tx.withdrawable(p, "eth", policy.playthrough_bps))
            .expect("withdrawable")
    };
    // 50_000 deposited, 20_000 played: 30_000 stay locked.
    assert_eq!(w(&a), 70_000 - 30_000);
    assert_eq!(w(&b), 0, "bob's remaining chips are all deposit");
    let eth = asset("eth");
    let ask =
        |chips| s.with_tx(|tx| tx.request_withdrawal(&a, &eth, chips, Some(DEST), &policy, 4));
    assert!(matches!(
        ask(39_991),
        Err(StoreError::WithdrawalLocked {
            max_chips: 39_990,
            ..
        })
    ));
    ask(39_990).expect("all the winnings");
    assert_eq!(w(&a), 0);
}

#[test]
fn auto_withdrawal_only_queues_what_is_unlocked() {
    let (s, a) = funded(); // 50_000 deposited
    let eth = asset("eth");
    let policy = locked_policy();
    s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), true, 1))
        .expect("auto on");
    // Cash out 3000 of the deposit without having played: nothing is queued.
    s.with_tx(|tx| tx.game_debit(&a, "eth", "t1", 3000, 2))
        .expect("sit");
    let none = s
        .with_tx(|tx| tx.game_cash_out(&a, &eth, "t1", 3000, &policy, 3))
        .expect("cash out");
    assert!(none.is_none(), "locked chips stay in the balance");
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000
    );
    // After playing 3000 through, 3000 are free; the cash-out of 5000 only
    // queues what is unlocked (and the fee comes out of it).
    s.with_tx(|tx| {
        tx.game_debit(&a, "eth", "t2", 5000, 4)?;
        tx.add_turnover(&a, "eth", 3000, policy.playthrough_bps)
    })
    .expect("play");
    let w = s
        .with_tx(|tx| tx.game_cash_out(&a, &eth, "t2", 5000, &policy, 5))
        .expect("cash out")
        .expect("queued");
    assert_eq!((w.chips, w.fee), (2990, 10));
}

#[test]
fn a_withdrawal_waits_for_its_delay_and_can_be_cancelled_meanwhile() {
    let (s, a) = funded();
    let eth = asset("eth");
    let policy = WithdrawalsConfig {
        playthrough_bps: 0,
        delay_secs: 600,
        new_address_delay_secs: 0,
    };
    let now = 1_000_000;
    let w = s
        .with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000, Some(DEST), &policy, now))
        .expect("request");
    assert_eq!(w.available_at, now + 600_000);
    let due = |at: u64| {
        s.with_read(|tx| tx.pending_withdrawals(31337, 10, at))
            .expect("pending")
            .len()
    };
    assert_eq!(due(now), 0, "not before the delay");
    assert_eq!(due(now + 599_999), 0);
    assert_eq!(due(now + 600_000), 1, "from available_at on");
    // Cancelling during the delay refunds as usual.
    let c = s
        .with_tx(|tx| tx.cancel_withdrawal(&a, &w.id, now + 1))
        .expect("cancel");
    assert_eq!(c.status, WithdrawalStatus::Cancelled);
    assert_eq!(
        s.with_read(|tx| tx.balance(&a, "eth")).expect("bal"),
        50_000
    );
    assert_eq!(due(now + 600_000), 0);
    // A zero delay is due at once.
    let w = s
        .with_tx(|tx| {
            tx.request_withdrawal(&a, &eth, 1000, Some(DEST), &WithdrawalsConfig::off(), now)
        })
        .expect("request");
    assert_eq!(w.available_at, now);
    assert_eq!(due(now), 1);
    assert_eq!(serde_json::to_value(&w).expect("json")["available_at"], now);
}

#[test]
fn a_new_address_waits_longer_and_cancelling_does_not_reset_the_clock() {
    let (s, a) = funded();
    let eth = asset("eth");
    let policy = WithdrawalsConfig {
        playthrough_bps: 0,
        delay_secs: 600,
        new_address_delay_secs: 86_400,
    };
    let day = 86_400_000;
    let t0 = 1_000_000;
    let ask = |address: &str, at: u64| {
        s.with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000, Some(address), &policy, at))
            .expect("request")
    };
    let first = ask(DEST, t0);
    assert_eq!(first.available_at, t0 + day);
    s.with_tx(|tx| tx.cancel_withdrawal(&a, &first.id, t0 + 1))
        .expect("cancel");
    // Asking again later does not restart the new-address clock.
    let again = ask(DEST, t0 + 3_600_000);
    assert_eq!(again.available_at, t0 + day);
    // Once the address is old enough only the plain delay applies.
    let later = ask(DEST, t0 + day + 1);
    assert_eq!(later.available_at, t0 + day + 1 + 600_000);
    // Another address starts its own clock.
    let other = "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc";
    assert_eq!(ask(other, t0 + day).available_at, t0 + 2 * day);
    // Another account's history does not count.
    let b = account(&s, "bob").id;
    fund(&s, &b, "eth", 5000, "trf-b");
    let w = s
        .with_tx(|tx| tx.request_withdrawal(&b, &eth, 1000, Some(DEST), &policy, t0 + 2 * day))
        .expect("bob");
    assert_eq!(w.available_at, t0 + 3 * day);
}

#[test]
fn a_saved_payout_address_starts_the_new_address_clock() {
    let (s, a) = funded();
    let eth = asset("eth");
    let policy = WithdrawalsConfig {
        playthrough_bps: 0,
        delay_secs: 600,
        new_address_delay_secs: 86_400,
    };
    let day = 86_400_000;
    s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), true, 1_000))
        .expect("save");
    // Saving the same address again keeps the first sighting.
    s.with_tx(|tx| tx.set_payout_settings(&a, Some(DEST), false, 50_000))
        .expect("save again");
    let w = s
        .with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000, None, &policy, 60_000))
        .expect("request");
    assert_eq!(
        w.available_at,
        1_000 + day,
        "saving first, then asking a minute later, does not skip the wait"
    );
    // A delay of zero for new addresses leaves just the plain delay.
    let plain = WithdrawalsConfig {
        new_address_delay_secs: 0,
        ..policy
    };
    let w = s
        .with_tx(|tx| tx.request_withdrawal(&a, &eth, 1000, None, &plain, 70_000))
        .expect("request");
    assert_eq!(w.available_at, 70_000 + 600_000);
}

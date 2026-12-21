//! House revenue: the append-only `revenue` table.
//!
//! Three kinds of chips end up with the house:
//! * `rake` taken from cash-game pots and `tournament_fee` taken at the start
//!   of a tournament leave the game's escrow ([`Tx::game_revenue`]); the
//!   runtime books them in the same transaction that persists the game.
//! * `withdrawal_fee` is booked by a database trigger in the statement that
//!   confirms a withdrawal; a failed or cancelled withdrawal refunds its fee
//!   with the chips instead.

use serde::Serialize;
use uuid::Uuid;

use super::{CachedSql, Result, StoreError, Tx, deposits::ser_u128, to_i64};
use crate::{
    config::{AssetConfig, AssetKind, ReferralsConfig},
    poker::engine::BASIS_POINTS,
};

/// Floor once, after weighting and applying the rate. Divide the product of
/// two u64s first, retaining the remainder so a third factor cannot overflow.
fn share(gross: u64, weight: u64, total: u64, bps: u16) -> Result<u64> {
    let weighted = u128::from(gross) * u128::from(weight);
    let total = u128::from(total);
    let rate = u128::from(bps);
    let scaled = weighted / total * rate + weighted % total * rate / total;
    u64::try_from(scaled / u128::from(BASIS_POINTS)).map_err(|_| StoreError::AmountTooLarge)
}

/// Why chips became house revenue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RevenueKind {
    /// Taken from a cash-game pot at settlement.
    Rake,
    /// House share of tournament buy-ins, taken when play starts.
    TournamentFee,
    /// Fee of a confirmed withdrawal.
    WithdrawalFee,
}

impl RevenueKind {
    /// The value stored in the `kind` column.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rake => "rake",
            Self::TournamentFee => "tournament_fee",
            Self::WithdrawalFee => "withdrawal_fee",
        }
    }
}

/// House revenue of one asset, in chips, as decimal strings in JSON (totals
/// are `u128` sums and may exceed what a JSON number holds exactly).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RevenueTotals {
    /// Cash-game rake.
    #[serde(serialize_with = "ser_u128")]
    pub rake: u128,
    /// Tournament fees.
    #[serde(serialize_with = "ser_u128")]
    pub tournament_fee: u128,
    /// Withdrawal fees of confirmed withdrawals.
    #[serde(serialize_with = "ser_u128")]
    pub withdrawal_fee: u128,
    /// Sum of the three.
    #[serde(serialize_with = "ser_u128")]
    pub total: u128,
}

/// [`RevenueTotals`] of one asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AssetRevenue {
    /// Asset id.
    pub asset: String,
    /// Chips by kind.
    #[serde(flatten)]
    pub totals: RevenueTotals,
}
/// Revenue a game books from escrow, shared with referrals by `weights`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GameRevenue<'a> {
    /// The game whose escrow pays.
    pub game: &'a str,
    pub asset: &'a AssetConfig,
    pub kind: RevenueKind,
    /// Chips before referral shares.
    pub gross: u64,
    /// Each player's contribution, the base of their referral shares.
    pub weights: &'a [(Uuid, u64)],
}

impl Tx<'_> {
    /// Moves `chips` from the game's escrow to house revenue (`Rake` or
    /// `TournamentFee`). The game's escrow must hold at least that much, in
    /// the same asset.
    pub fn game_revenue(
        &self,
        game: &str,
        asset: &str,
        kind: RevenueKind,
        chips: u64,
        now: u64,
    ) -> Result<()> {
        if kind == RevenueKind::WithdrawalFee {
            return Err(StoreError::Invalid(
                "withdrawal fees are booked when the withdrawal confirms".into(),
            ));
        }
        if chips == 0 {
            return Ok(());
        }
        self.book_net(game, asset, kind, chips, now)
    }

    /// Pay both sides of each invitation from escrow, then book only the
    /// remainder. Unreferred players still contribute to the denominator.
    pub(crate) fn share_game_revenue(
        &self,
        revenue: GameRevenue<'_>,
        rates: &ReferralsConfig,
        now: u64,
    ) -> Result<()> {
        let GameRevenue {
            game,
            asset,
            kind,
            gross,
            weights,
        } = revenue;
        if kind == RevenueKind::WithdrawalFee
            || gross == 0
            || asset.kind == AssetKind::Play
            || (rates.inviter_bps == 0 && rates.friend_bps == 0)
        {
            return self.game_revenue(game, &asset.id, kind, gross, now);
        }
        let total = weights
            .iter()
            .try_fold(0u64, |sum, (_, w)| sum.checked_add(*w))
            .filter(|sum| *sum > 0)
            .ok_or_else(|| StoreError::Invariant("invalid revenue weights".into()))?;
        let mut net = gross;
        for &(player, weight) in weights {
            let inviter_share = share(gross, weight, total, rates.inviter_bps)?;
            let friend_share = share(gross, weight, total, rates.friend_bps)?;
            if inviter_share == 0 && friend_share == 0 {
                continue;
            }
            let friend = player.to_string();
            let inviter: Option<String> = self.conn().query_row_cached(
                "SELECT i.id FROM accounts f LEFT JOIN accounts i ON i.invite_number = f.invited_by
                 WHERE f.id = ?1",
                [&friend],
                |r| r.get(0),
            )?;
            if let Some(inviter) = inviter {
                for (account, amount, reason) in [
                    (&inviter, inviter_share, "referral_inviter"),
                    (&friend, friend_share, "referral_friend"),
                ] {
                    net = net.checked_sub(amount).ok_or_else(|| {
                        StoreError::Invariant("referrals exceed game revenue".into())
                    })?;
                    self.escrow_credit(account, &asset.id, game, amount, reason, now)?;
                }
            }
        }
        if net == 0 && kind == RevenueKind::Rake {
            return Ok(());
        }
        self.book_net(game, &asset.id, kind, net, now)
    }

    fn book_net(
        &self,
        game: &str,
        asset: &str,
        kind: RevenueKind,
        chips: u64,
        now: u64,
    ) -> Result<()> {
        let amount = to_i64(chips)?;
        if self.escrow(game)? < chips {
            return Err(StoreError::InsufficientEscrow);
        }
        self.conn().execute_cached(
            "INSERT INTO revenue (asset, kind, chips, ref, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![asset, kind.as_str(), amount, game, to_i64(now)?],
        )?;
        Ok(())
    }

    /// Revenue per asset (optionally of one asset), counting only bookings made
    /// at or after `since` (Unix ms). Assets without revenue appear with zeros
    /// when named in `include`.
    pub fn revenue(
        &self,
        asset: Option<&str>,
        since: Option<u64>,
        include: &[&str],
    ) -> Result<Vec<AssetRevenue>> {
        let mut ids: std::collections::BTreeSet<String> = include
            .iter()
            .filter(|id| asset.is_none_or(|a| a == **id))
            .map(|id| (*id).to_owned())
            .collect();
        let mut st = self.conn().prepare_cached(
            "SELECT DISTINCT asset FROM revenue WHERE (?1 IS NULL OR asset = ?1)",
        )?;
        for id in st.query_map([asset], |r| r.get::<_, String>(0))? {
            ids.insert(id?);
        }
        ids.into_iter()
            .map(|id| {
                Ok(AssetRevenue {
                    totals: self.revenue_totals(&id, since)?,
                    asset: id,
                })
            })
            .collect()
    }

    /// Revenue of one asset by kind.
    pub fn revenue_totals(&self, asset: &str, since: Option<u64>) -> Result<RevenueTotals> {
        let since = to_i64(since.unwrap_or(0))?;
        let sum = |kind: RevenueKind| {
            self.sum_u128(
                "chips",
                "FROM revenue WHERE asset = ?1 AND kind = ?2 AND created_at >= ?3",
                &[&asset, &kind.as_str(), &since],
            )
        };
        let (rake, tournament_fee, withdrawal_fee) = (
            sum(RevenueKind::Rake)?,
            sum(RevenueKind::TournamentFee)?,
            sum(RevenueKind::WithdrawalFee)?,
        );
        let total = rake
            .checked_add(tournament_fee)
            .and_then(|t| t.checked_add(withdrawal_fee))
            .ok_or_else(|| StoreError::Invariant("revenue total overflows u128".into()))?;
        Ok(RevenueTotals {
            rake,
            tournament_fee,
            withdrawal_fee,
            total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    const DEST: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    #[test]
    fn shares_floor_once_without_overflow() {
        assert_eq!(share(7, 1, 2, 3000).unwrap(), 1);
        assert_eq!(
            share(u64::MAX, u64::MAX, u64::MAX, 10000).unwrap(),
            u64::MAX
        );
    }

    #[test]
    fn referrals_reduce_only_real_game_revenue_and_roll_back_on_replay() {
        let s = store();
        let cfg = cfg();
        let inviter = account(&s, "alice");
        let friend = s
            .with_tx(|tx| {
                tx.create_account_with_invite(
                    "bob",
                    &cfg.accounts,
                    &cfg.assets,
                    1,
                    Some(inviter.invite_number),
                )
            })
            .unwrap()
            .account;
        let alice = inviter.id.parse::<Uuid>().unwrap();
        let bob = friend.id.parse::<Uuid>().unwrap();
        let real = asset("eth");
        let play = asset("play");
        fund(&s, &friend.id, "eth", 1000, "fund");
        let fees = |tx: &Tx<'_>| {
            tx.share_game_revenue(
                GameRevenue {
                    game: "t",
                    asset: &real,
                    kind: RevenueKind::TournamentFee,
                    gross: 200,
                    weights: &[(alice, 100), (bob, 100)],
                },
                &cfg.referrals,
                3,
            )
        };
        s.with_tx(|tx| {
            tx.game_debit(&friend.id, "eth", "t", 600, 1)?;
            tx.game_debit(&friend.id, "eth", "c", 400, 1)?;
            tx.game_debit(&friend.id, "play", "p", 400, 1)?;
            for (game, asset) in [("c", &real), ("p", &play)] {
                tx.share_game_revenue(
                    GameRevenue {
                        game,
                        asset,
                        kind: RevenueKind::Rake,
                        gross: 400,
                        weights: &[(alice, 3000), (bob, 1000)],
                    },
                    &cfg.referrals,
                    2,
                )?;
                tx.check_escrow(game, 0)?;
            }
            fees(tx)
        })
        .unwrap();
        // The second booking fails after both journal credits. Neither survives.
        assert!(s.with_tx(fees).is_err());
        s.with_read(|tx| {
            tx.check_escrow("t", 400)?;
            assert_eq!(tx.balance(&inviter.id, "eth")?, 10);
            assert_eq!(tx.balance(&friend.id, "eth")?, 20);
            let totals = tx.revenue_totals("eth", None)?;
            assert_eq!((totals.rake, totals.tournament_fee), (385, 185));
            assert_eq!(tx.revenue_totals("play", None)?.rake, 400);
            tx.check_treasury(&[])?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn game_revenue_leaves_escrow_and_keeps_the_invariant() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "g1", 1000, 1))
            .expect("seat");
        s.with_tx(|tx| {
            tx.game_revenue("g1", "play", RevenueKind::Rake, 30, 2)?;
            tx.game_revenue("g1", "play", RevenueKind::Rake, 0, 2)?; // zero is a no-op
            tx.game_revenue("g1", "play", RevenueKind::TournamentFee, 70, 3)?;
            tx.check_escrow("g1", 900)
        })
        .expect("book");
        let totals = s
            .with_read(|tx| tx.revenue_totals("play", None))
            .expect("totals");
        assert_eq!(
            totals,
            RevenueTotals {
                rake: 30,
                tournament_fee: 70,
                withdrawal_fee: 0,
                total: 100
            }
        );
        // `since` counts bookings at or after the time given.
        let late = s
            .with_read(|tx| tx.revenue_totals("play", Some(3)))
            .expect("late");
        assert_eq!((late.rake, late.tournament_fee), (0, 70));
        s.with_read(|tx| tx.check_treasury(&["play"]))
            .expect("invariant");
        let all = s
            .with_read(|tx| tx.revenue(None, None, &["eth"]))
            .expect("all");
        assert_eq!(
            all.iter().map(|r| r.asset.as_str()).collect::<Vec<_>>(),
            ["eth", "play"]
        );
        let one = s
            .with_read(|tx| tx.revenue(Some("eth"), None, &["eth", "play"]))
            .expect("one");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].totals, RevenueTotals::default());
    }

    #[test]
    fn game_revenue_is_checked_against_the_escrow() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| tx.game_debit(&a.id, "play", "g1", 100, 1))
            .expect("seat");
        assert!(matches!(
            s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::Rake, 101, 2)),
            Err(StoreError::InsufficientEscrow)
        ));
        assert!(matches!(
            s.with_tx(|tx| tx.game_revenue("nobody", "play", RevenueKind::Rake, 1, 2)),
            Err(StoreError::InsufficientEscrow)
        ));
        // The database refuses revenue booked against another asset's escrow.
        assert!(
            s.with_tx(|tx| tx.game_revenue("g1", "eth", RevenueKind::Rake, 1, 2))
                .is_err()
        );
        assert!(matches!(
            s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::WithdrawalFee, 1, 2)),
            Err(StoreError::Invalid(_))
        ));
        // A tournament starts once.
        s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::TournamentFee, 5, 2))
            .expect("first");
        assert!(
            s.with_tx(|tx| tx.game_revenue("g1", "play", RevenueKind::TournamentFee, 5, 3))
                .is_err()
        );
        assert_eq!(s.with_read(|tx| tx.escrow("g1")).expect("escrow"), 95);
    }

    #[test]
    fn revenue_is_append_only() {
        let s = store();
        let a = account(&s, "alice");
        s.with_tx(|tx| {
            tx.game_debit(&a.id, "play", "g1", 100, 1)?;
            tx.game_revenue("g1", "play", RevenueKind::Rake, 5, 2)
        })
        .expect("book");
        for sql in ["DELETE FROM revenue", "UPDATE revenue SET chips = 99"] {
            assert!(
                s.with_tx(|tx| Ok(tx.conn().execute_cached(sql, [])?))
                    .is_err(),
                "{sql}"
            );
        }
    }

    #[test]
    fn a_confirmed_withdrawal_books_its_fee_and_a_failed_one_refunds_it() {
        let s = store();
        let a = account(&s, "alice");
        let eth = asset("eth"); // withdrawal_fee = 10
        fund(&s, &a.id, "eth", 10_000, "t1");
        let w1 = s
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &a.id,
                    &eth,
                    1000,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    2,
                )
            })
            .expect("w1");
        let w2 = s
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &a.id,
                    &eth,
                    1500,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    2,
                )
            })
            .expect("w2");
        let w3 = s
            .with_tx(|tx| {
                tx.request_withdrawal(
                    &a.id,
                    &eth,
                    1500,
                    Some(DEST),
                    &crate::config::WithdrawalsConfig::off(),
                    2,
                )
            })
            .expect("w3");
        let fees = |s: &crate::store::Store| {
            s.with_read(|tx| tx.revenue_totals("eth", None))
                .expect("totals")
                .withdrawal_fee
        };
        assert_eq!(fees(&s), 0, "holds are not revenue yet");
        s.with_tx(|tx| {
            tx.mark_signed(&w1.id, 0, &[1], "0x01", 3)?;
            tx.mark_broadcast(&w1.id, 3)?;
            tx.mark_confirmed(&w1.id, 9, 4)?;
            tx.mark_signed(&w2.id, 1, &[2], "0x02", 3)?;
            tx.mark_failed(&w2.id, "reverted", 4)?;
            tx.cancel_withdrawal(&a.id, &w3.id, 4).map(|_| ())
        })
        .expect("lifecycle");
        assert_eq!(fees(&s), 10);
        let r = s
            .with_read(|tx| tx.check_treasury(&["eth"]))
            .expect("invariant");
        let e = r.assets.iter().find(|x| x.asset == "eth").expect("eth");
        assert_eq!((e.withdrawn, e.holds, e.revenue.total), (1000, 0, 10));
        // Once per withdrawal: the unique index also guards the trigger.
        assert!(
            s.with_tx(|tx| {
                Ok(tx.conn().execute_cached(
                    "INSERT INTO revenue (asset, kind, chips, ref, created_at)
                     VALUES ('eth', 'withdrawal_fee', 10, ?1, 5)",
                    [&w1.id],
                )?)
            })
            .is_err()
        );
    }

    #[test]
    fn revenue_breaks_the_invariant_when_it_is_not_backed_by_escrow() {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 100, "t1");
        // A booking that bypasses the escrow trigger (a withdrawal fee with no
        // withdrawal) must be caught by the invariant.
        s.with_tx(|tx| {
            Ok(tx.conn().execute_cached(
                "INSERT INTO revenue (asset, kind, chips, ref, created_at)
                 VALUES ('eth', 'withdrawal_fee', 1, 'phantom', 1)",
                [],
            )?)
        })
        .expect("insert");
        assert!(s.with_read(|tx| tx.check_treasury(&["eth"])).is_err());
    }
}

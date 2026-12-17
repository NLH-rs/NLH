//! Deposit play-through: deposited chips unlock for withdrawal as the account
//! plays them through real-money pots.
//!
//! Per account and withdrawable asset the store keeps `deposited` (chips
//! credited by deposits) and `turnover` (chips the account put into pots at
//! settlement, after uncalled returns, plus tournament entries). With the
//! configured share `bps` the deposits are fully unlocked once
//! `turnover >= required = ceil(deposited * bps / 10000)`; before that
//! `locked = deposited - floor(deposited * turnover / required)`. Both
//! roundings go against the player, so a chip never unlocks early. What the
//! account holds above `locked` (winnings, referral shares) is withdrawable.
//!
//! Turnover is capped at `required`: play beyond what the deposits so far
//! need cannot be banked towards deposits that have not happened yet.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, params};

use super::{CachedSql, Result, Tx, to_i64, to_u64};
use crate::{config::MAX_CHIPS, poker::engine::BASIS_POINTS};

/// The play-through counters of one account and asset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayThrough {
    /// Chips credited by deposits.
    pub deposited: u64,
    /// Chips played through real-money pots (capped, see the module docs).
    pub turnover: u64,
}

impl PlayThrough {
    /// Turnover that unlocks every deposited chip at `bps` (rounded up).
    pub fn required(&self, bps: u16) -> u64 {
        let required =
            (u128::from(self.deposited) * u128::from(bps)).div_ceil(u128::from(BASIS_POINTS));
        u64::try_from(required).unwrap_or(u64::MAX)
    }

    /// Deposited chips still locked at `bps` (rounded up, never below the truth).
    pub fn locked(&self, bps: u16) -> u64 {
        let required = self.required(bps);
        if required == 0 || self.turnover >= required {
            return 0;
        }
        let unlocked =
            u128::from(self.deposited) * u128::from(self.turnover) / u128::from(required);
        // `turnover < required` keeps `unlocked < deposited`.
        self.deposited
            .saturating_sub(u64::try_from(unlocked).unwrap_or(u64::MAX))
    }

    /// Chips of play that still release every locked chip.
    pub fn to_play(&self, bps: u16) -> u64 {
        self.required(bps).saturating_sub(self.turnover)
    }
}

impl Tx<'_> {
    /// The counters of `account` for `asset` (zeros before the first deposit).
    pub fn playthrough(&self, account: &str, asset: &str) -> Result<PlayThrough> {
        let row: Option<(i64, i64)> = self
            .conn()
            .query_row_cached(
                "SELECT deposited, turnover FROM playthrough WHERE account = ?1 AND asset = ?2",
                [account, asset],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map_or(Ok(PlayThrough::default()), |(deposited, turnover)| {
            Ok(PlayThrough {
                deposited: to_u64(deposited)?,
                turnover: to_u64(turnover)?,
            })
        })
    }

    /// Chips still locked per asset, for every asset the account deposited.
    pub fn locked_chips(&self, account: &str, bps: u16) -> Result<BTreeMap<String, u64>> {
        let mut st = self.conn().prepare_cached(
            "SELECT asset, deposited, turnover FROM playthrough WHERE account = ?1",
        )?;
        let rows = st.query_map([account], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (asset, deposited, turnover) = row?;
            let pt = PlayThrough {
                deposited: to_u64(deposited)?,
                turnover: to_u64(turnover)?,
            };
            out.insert(asset, pt.locked(bps));
        }
        Ok(out)
    }

    /// Counts credited deposit chips (called by the deposit that credits them).
    pub(super) fn add_deposited(&self, account: &str, asset: &str, chips: u64) -> Result<()> {
        if chips == 0 {
            return Ok(());
        }
        let current = self.playthrough(account, asset)?;
        let deposited = current.deposited.saturating_add(chips).min(MAX_CHIPS);
        self.conn().execute_cached(
            "INSERT INTO playthrough (account, asset, deposited, turnover) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account, asset) DO UPDATE SET deposited = excluded.deposited",
            params![
                account,
                asset,
                to_i64(deposited)?,
                to_i64(current.turnover)?
            ],
        )?;
        Ok(())
    }

    /// Counts `chips` the account put into real-money pots, up to what its
    /// deposits require at `bps`. A no-op without deposits or with `bps = 0`.
    pub fn add_turnover(&self, account: &str, asset: &str, chips: u64, bps: u16) -> Result<()> {
        if chips == 0 || bps == 0 {
            return Ok(());
        }
        let current = self.playthrough(account, asset)?;
        let turnover = current
            .turnover
            .saturating_add(chips)
            .min(current.required(bps))
            .max(current.turnover);
        if turnover != current.turnover {
            self.conn().execute_cached(
                "UPDATE playthrough SET turnover = ?3 WHERE account = ?1 AND asset = ?2",
                params![account, asset, to_i64(turnover)?],
            )?;
            // `locked` and `withdrawable` of the account changed.
            self.touch(account);
        }
        Ok(())
    }

    /// Chips of `asset` the account may withdraw now (fee included): the free
    /// balance minus the deposits still locked.
    pub fn withdrawable(&self, account: &str, asset: &str, bps: u16) -> Result<u64> {
        let locked = self.playthrough(account, asset)?.locked(bps);
        Ok(self.balance(account, asset)?.saturating_sub(locked))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    fn pt(deposited: u64, turnover: u64) -> PlayThrough {
        PlayThrough {
            deposited,
            turnover,
        }
    }

    #[test]
    fn lock_arithmetic() {
        // Disabled, nothing deposited, or fully played through: nothing locked.
        assert_eq!(pt(1000, 0).locked(0), 0);
        assert_eq!(pt(0, 0).locked(10_000), 0);
        assert_eq!(pt(1000, 1000).locked(10_000), 0);
        assert_eq!(pt(1000, 5000).locked(10_000), 0);
        // Everything is locked before the first chip is played.
        assert_eq!(pt(1000, 0).locked(10_000), 1000);
        // Unlocks in proportion.
        assert_eq!(pt(1000, 250).locked(10_000), 750);
        assert_eq!(pt(1000, 999).locked(10_000), 1);
        // Half play-through: 500 of play releases all 1000.
        assert_eq!(pt(1000, 250).locked(5000), 500);
        assert_eq!(pt(1000, 500).locked(5000), 0);
        assert_eq!(pt(1000, 0).to_play(5000), 500);
        assert_eq!(pt(1000, 250).to_play(10_000), 750);
        assert_eq!(pt(1000, 1000).to_play(10_000), 0);
    }

    #[test]
    fn rounding_never_unlocks_early() {
        // 1 of 3 played: floor(1 * 1 / 3) = 0 unlocked, not 1.
        assert_eq!(pt(1, 0).locked(10_000), 1);
        assert_eq!(pt(3, 1).locked(10_000), 2);
        assert_eq!(pt(10, 3).locked(10_000), 7);
        // required rounds up: 3 * 3333 bps = 0.9999 -> 1 chip must be played.
        assert_eq!(pt(3, 0).required(3333), 1);
        assert_eq!(pt(3, 0).locked(3333), 3);
        assert_eq!(pt(3, 1).locked(3333), 0);
        // Whatever the numbers, the unlocked share never exceeds the played share.
        for deposited in 1..40u64 {
            for bps in [1u16, 777, 3333, 5000, 9999, 10_000] {
                for turnover in 0..=deposited {
                    let p = pt(deposited, turnover);
                    let unlocked = deposited - p.locked(bps);
                    let played = u128::from(turnover) * u128::from(BASIS_POINTS) / u128::from(bps);
                    assert!(
                        u128::from(unlocked) <= played,
                        "deposited {deposited} turnover {turnover} bps {bps}"
                    );
                    assert_eq!(p.locked(bps) == 0, turnover >= p.required(bps));
                }
            }
        }
        // Large values do not overflow.
        assert_eq!(pt(u64::MAX, 0).locked(10_000), u64::MAX);
        assert_eq!(pt(u64::MAX, u64::MAX / 2).locked(10_000), u64::MAX / 2 + 1);
    }

    #[test]
    fn deposits_and_turnover_accumulate_and_are_capped() {
        let s = store();
        let a = account(&s, "alice");
        // No deposit yet: turnover is not recorded.
        s.with_tx(|tx| tx.add_turnover(&a.id, "eth", 500, 10_000))
            .expect("no row");
        assert_eq!(
            s.with_read(|tx| tx.playthrough(&a.id, "eth")).expect("pt"),
            PlayThrough::default()
        );
        fund(&s, &a.id, "eth", 1000, "t-1");
        s.with_tx(|tx| tx.add_turnover(&a.id, "eth", 400, 10_000))
            .expect("turnover");
        assert_eq!(
            s.with_read(|tx| tx.playthrough(&a.id, "eth")).expect("pt"),
            pt(1000, 400)
        );
        // Play beyond the requirement is not banked for later deposits.
        s.with_tx(|tx| tx.add_turnover(&a.id, "eth", 5000, 10_000))
            .expect("turnover");
        assert_eq!(
            s.with_read(|tx| tx.playthrough(&a.id, "eth")).expect("pt"),
            pt(1000, 1000)
        );
        fund(&s, &a.id, "eth", 500, "t-2");
        assert_eq!(
            s.with_read(|tx| tx.locked_chips(&a.id, 10_000))
                .expect("locked")
                .get("eth"),
            Some(&500)
        );
        // Disabled: nothing recorded.
        s.with_tx(|tx| tx.add_turnover(&a.id, "eth", 100, 0))
            .expect("off");
        assert_eq!(
            s.with_read(|tx| tx.playthrough(&a.id, "eth"))
                .expect("pt")
                .turnover,
            1000
        );
        // Another asset is independent.
        assert_eq!(
            s.with_read(|tx| tx.playthrough(&a.id, "play")).expect("pt"),
            PlayThrough::default()
        );
    }

    #[test]
    fn withdrawable_is_balance_above_the_lock() {
        let s = store();
        let a = account(&s, "alice");
        fund(&s, &a.id, "eth", 1000, "t-1");
        let w = |bps| {
            s.with_read(|tx| tx.withdrawable(&a.id, "eth", bps))
                .expect("withdrawable")
        };
        assert_eq!(w(10_000), 0, "a fresh deposit is locked");
        assert_eq!(w(0), 1000, "the lock is off");
        s.with_tx(|tx| tx.add_turnover(&a.id, "eth", 300, 10_000))
            .expect("play");
        assert_eq!(w(10_000), 300);
        let locked = s
            .with_read(|tx| Ok(tx.playthrough(&a.id, "eth")?.locked(10_000)))
            .expect("read");
        assert_eq!(locked, 700);
    }
}

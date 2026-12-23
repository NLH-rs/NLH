//! Cash-table operations: create, join, rebuy, leave, act and quick seat.

use std::ops::RangeInclusive;

use uuid::Uuid;

use super::{
    GameError,
    commit::{Move, Staged},
    ids,
    model::{ActionRequest, CashEntry, Control, CreateTable, QuickSeat, Seating, TableDetail},
    registry::{Games, Registry, check_turn_deadline},
};
use crate::{
    config::CashPreset,
    poker::{RuleError, cash::CashTable, rng},
};

impl Games {
    /// Opens a user-owned table.
    pub fn create_table(
        &self,
        owner: Uuid,
        req: &CreateTable,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let name = self.game_name(&req.name)?;
        self.asset(&req.asset)?;
        // The rake is house policy: user-created tables always get the defaults.
        let rake = self.cfg.rake.policy(req.big_blind, None, None)?;
        let table = CashTable::new(req.config(rake))?;
        let mut reg = self.lock();
        reg.admit()?;
        self.check_table_capacity(&reg)?;
        self.check_owner_quota(&reg, owner)?;
        let mut entry = self.new_cash_entry(name, &req.asset, Some(owner), None, table, now);
        entry.settle(now);
        let id = entry.id;
        self.apply(&mut reg, Staged::Cash(Box::new(entry), Vec::new()), now)?;
        self.detail_of(&reg, id, Some(owner), now)
    }

    /// Removes an empty table; only its owner may.
    pub fn delete_table(&self, id: Uuid, player: Uuid, now: u64) -> Result<(), GameError> {
        let mut reg = self.lock();
        let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
        if e.meta.owner != Some(player) {
            return Err(GameError::Forbidden("only the owner can delete a table"));
        }
        if !e.table.is_empty() {
            return Err(GameError::Conflict("the table is not empty".into()));
        }
        self.apply(&mut reg, Staged::CloseCash(id), now)
    }

    /// Takes a seat with `buy_in` chips (random seat unless `seat` is given).
    pub fn join(
        &self,
        id: Uuid,
        seating: Seating<'_>,
        buy_in: u64,
        seat: Option<usize>,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let Seating { player, name, ip } = seating;
        let mut reg = self.lock();
        reg.admit()?;
        let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
        let allowed = self.allowed_buy_in(&reg, e, player, now);
        if !e.table.contains(player) {
            self.check_table_limit(&reg, player)?;
            if self.seat_conflict(&reg, id, player, ip) {
                return Err(RuleError::SameAddress.into());
            }
        }
        let detail = self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                join_seat(e, player, buy_in, seat, allowed)?;
                moves.push(Move::Debit(player, buy_in));
                e.meta.names.insert(player, name.to_owned());
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )?;
        self.note_seat(&mut reg, id, player, ip);
        Ok(detail)
    }

    /// Adds chips to the player's stack.
    pub fn rebuy(
        &self,
        id: Uuid,
        player: Uuid,
        chips: u64,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        reg.admit()?;
        self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                e.table.rebuy(player, chips)?;
                moves.push(Move::Debit(player, chips));
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )
    }

    /// Leaves the table: immediately between hands, otherwise the seat folds
    /// and is cashed out when the hand ends.
    pub fn leave(&self, id: Uuid, player: Uuid, now: u64) -> Result<TableDetail, GameError> {
        self.request_leave(id, player, now, false)
    }

    /// Cashes out after the current hand without forfeiting participation.
    pub fn leave_after_hand(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        self.request_leave(id, player, now, true)
    }

    fn request_leave(
        &self,
        id: Uuid,
        player: Uuid,
        now: u64,
        after_hand: bool,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                let outs = if after_hand {
                    e.table.leave_after_hand(player, now)?
                } else {
                    let outs = e.table.leave(player, now)?;
                    // The fold a leave may cause is the server's, not the agent's.
                    e.meta.set_control(player, Control::Owner);
                    outs
                };
                moves.extend(Move::cash_outs(outs));
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )
    }

    /// Plays an action at a cash table. `by` says whether the owner or an
    /// agent key acted; the seat is marked accordingly (`agent` in the view).
    pub fn act(
        &self,
        id: Uuid,
        player: Uuid,
        by: Control,
        req: &ActionRequest,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let mut reg = self.lock();
        self.mutate_cash(
            &mut reg,
            id,
            now,
            |e, moves| {
                if e.revision != req.revision {
                    return Err(GameError::Stale {
                        current: e.revision,
                        given: req.revision,
                    });
                }
                check_turn_deadline(e.table.turn_mark(), player, now, &self.timing)?;
                let outs = e.table.act(player, req.action.clone(), now)?;
                moves.extend(Move::cash_outs(outs));
                e.meta.accepted_action(player, by);
                Ok(())
            },
            |reg, e| self.detail(reg, e, Some(player), now),
        )
    }

    /// Random matching: seats the player at a uniformly random table with a
    /// free seat that matches, opening a lobby preset table if none does.
    /// Tables with players come first, so two people who want the same game
    /// never wait for each other at two empty tables.
    /// Tables the player may not join (already seated, the buy-in outside
    /// their range, an account from the same address, see `ip`) are skipped.
    pub fn quick_seat(
        &self,
        seating: Seating<'_>,
        req: &QuickSeat,
        now: u64,
    ) -> Result<TableDetail, GameError> {
        let Seating { player, name, ip } = seating;
        let mut reg = self.lock();
        reg.admit()?;
        let target = self.quick_seat_target(&reg, req)?;
        let presets: Vec<&CashPreset> = match target {
            Target::Preset(name) => self
                .cfg
                .lobby
                .cash
                .iter()
                .filter(|c| c.name == name)
                .collect(),
            Target::Asset { asset, big_blind } => self
                .cfg
                .lobby
                .cash
                .iter()
                .filter(|c| c.asset == asset && big_blind.is_none_or(|bb| c.big_blind == bb))
                .collect(),
            // Tables users opened have no preset to open more of.
            Target::UserGame(_) => Vec::new(),
        };
        let matches = |e: &CashEntry| match target {
            Target::Preset(name) => e.meta.lobby.as_deref() == Some(name),
            Target::Asset { asset, big_blind } => {
                e.meta.asset == asset && big_blind.is_none_or(|bb| e.table.config().big_blind == bb)
            }
            Target::UserGame(id) => {
                e.meta.lobby.is_none() && ids::table_game_id(&e.meta.asset, e.table.config()) == id
            }
        };
        let buy_in = req.buy_in;
        self.check_table_limit(&reg, player)?;
        let in_range = |reg: &Registry, e: &CashEntry| {
            self.allowed_buy_in(reg, e, player, now).contains(&buy_in)
        };
        let (peopled, empty): (Vec<&CashEntry>, Vec<&CashEntry>) = reg
            .cash
            .values()
            .filter(|e| {
                matches(e)
                    && e.table.free_seats() > 0
                    && !e.table.contains(player)
                    && in_range(&reg, e)
                    && !self.seat_conflict(&reg, e.id, player, ip)
            })
            .partition(|e| e.table.players().any(|p| !e.table.is_leaving(p)));
        let candidates = if peopled.is_empty() { empty } else { peopled };
        if !candidates.is_empty() {
            let id = candidates[rng::below(candidates.len())].id;
            let allowed = {
                let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
                self.allowed_buy_in(&reg, e, player, now)
            };
            let detail = self.mutate_cash(
                &mut reg,
                id,
                now,
                |e, moves| {
                    join_seat(e, player, buy_in, None, allowed)?;
                    moves.push(Move::Debit(player, buy_in));
                    e.meta.names.insert(player, name.to_owned());
                    Ok(())
                },
                |reg, e| self.detail(reg, e, Some(player), now),
            )?;
            self.note_seat(&mut reg, id, player, ip);
            return Ok(detail);
        }
        if reg.seats.of(player).is_some_and(|mine| {
            mine.cash
                .iter()
                .filter_map(|id| reg.cash.get(id))
                .any(matches)
        }) {
            // Never open another table just for an already seated player.
            return Err(GameError::Rule(RuleError::AlreadySeated));
        }
        let preset_range = |reg: &Registry, c: &CashPreset| {
            self.allowed_preset_buy_in(reg, &c.name, c.min_buy_in..=c.max_buy_in, player, now)
        };
        let eligible: Vec<&CashPreset> = presets
            .iter()
            .copied()
            .filter(|c| preset_range(&reg, c).contains(&buy_in))
            .collect();
        if eligible.is_empty() {
            let ranges: Vec<RangeInclusive<u64>> = if presets.is_empty() {
                reg.cash
                    .values()
                    .filter(|e| matches(e))
                    .map(|e| self.allowed_buy_in(&reg, e, player, now))
                    .collect()
            } else {
                presets.iter().map(|c| preset_range(&reg, c)).collect()
            };
            if ranges.is_empty() {
                return Err(GameError::NotFound("table or preset"));
            }
            if presets.is_empty() && ranges.iter().any(|r| r.contains(&buy_in)) {
                // Tables of this game exist and take the buy-in: either the
                // free seats are barred by the address rule, or all are full.
                let barred = reg.cash.values().any(|e| {
                    matches(e)
                        && e.table.free_seats() > 0
                        && in_range(&reg, e)
                        && self.seat_conflict(&reg, e.id, player, ip)
                });
                return Err(if barred {
                    RuleError::SameAddress
                } else {
                    RuleError::TableFull
                }
                .into());
            }
            return Err(buy_in_error(&ranges));
        }
        let preset = eligible[rng::below(eligible.len())];
        self.check_table_capacity(&reg)?;
        let mut entry = self.preset_entry(preset, now)?;
        join_seat(&mut entry, player, buy_in, None, preset_range(&reg, preset))?;
        entry.meta.names.insert(player, name.to_owned());
        entry.settle(now);
        let id = entry.id;
        self.apply(
            &mut reg,
            Staged::Cash(Box::new(entry), vec![Move::Debit(player, buy_in)]),
            now,
        )?;
        self.note_seat(&mut reg, id, player, ip);
        self.detail_of(&reg, id, Some(player), now)
    }

    /// Resolves what a quick seat request asks for, checking that it names
    /// exactly one of `game`, `preset` or `asset`.
    fn quick_seat_target<'a>(
        &'a self,
        reg: &Registry,
        req: &'a QuickSeat,
    ) -> Result<Target<'a>, GameError> {
        match (&req.game, &req.preset, &req.asset) {
            (Some(game), None, None) => {
                if req.big_blind.is_some() {
                    return Err(GameError::Invalid(
                        "big_blind can only be combined with asset".into(),
                    ));
                }
                if let Some(preset) = self
                    .cfg
                    .lobby
                    .cash
                    .iter()
                    .find(|c| ids::slug(&c.name) == *game)
                {
                    return Ok(Target::Preset(&preset.name));
                }
                let exists = reg.cash.values().any(|e| {
                    e.meta.lobby.is_none()
                        && ids::table_game_id(&e.meta.asset, e.table.config()) == *game
                });
                if exists {
                    Ok(Target::UserGame(game))
                } else {
                    Err(GameError::NotFound("game"))
                }
            }
            (None, Some(preset), None) => {
                if req.big_blind.is_some() {
                    return Err(GameError::Invalid(
                        "big_blind can only be combined with asset".into(),
                    ));
                }
                let preset = self
                    .cfg
                    .lobby
                    .cash
                    .iter()
                    .find(|c| c.name == *preset)
                    .ok_or(GameError::NotFound("preset"))?;
                Ok(Target::Preset(&preset.name))
            }
            (None, None, Some(asset)) => {
                self.asset(asset)?;
                Ok(Target::Asset {
                    asset,
                    big_blind: req.big_blind,
                })
            }
            _ => Err(GameError::Invalid(
                "give exactly one of game, preset or asset".into(),
            )),
        }
    }
}

/// What a quick seat request is for.
#[derive(Clone, Copy)]
enum Target<'a> {
    /// The tables of the lobby preset with this name.
    Preset(&'a str),
    /// Any table of an asset, optionally of one big blind.
    Asset {
        asset: &'a str,
        big_blind: Option<u64>,
    },
    /// The tables users opened with the stakes of this game id.
    UserGame(&'a str),
}

/// Seats `player` at `e` within the buy-in range `allowed` for them. An
/// out-of-range buy-in is reported with that range in the message.
fn join_seat(
    e: &mut CashEntry,
    player: Uuid,
    buy_in: u64,
    seat: Option<usize>,
    allowed: RangeInclusive<u64>,
) -> Result<(), GameError> {
    match e.table.join_within(player, buy_in, seat, allowed.clone()) {
        Ok(_) => Ok(()),
        Err(RuleError::BuyInOutOfRange) => Err(buy_in_error(&[allowed])),
        Err(other) => Err(other.into()),
    }
}

/// `buy_in_out_of_range` naming what this player may bring.
fn buy_in_error(ranges: &[RangeInclusive<u64>]) -> GameError {
    let mut texts: Vec<String> = ranges
        .iter()
        .map(|r| format!("between {} and {} chips", r.start(), r.end()))
        .collect();
    texts.dedup();
    GameError::BuyInOutOfRange(format!("the buy-in must be {}", texts.join(" or ")))
}

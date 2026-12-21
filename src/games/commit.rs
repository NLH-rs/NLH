//! Commit machinery: ledger movements and snapshots are written in one
//! transaction ([`Games::commit`]) before the registry is updated
//! ([`Games::publish`]).

use std::collections::BTreeMap;

use uuid::Uuid;

use super::registry::{Games, KIND_TABLE, KIND_TOURNAMENT, Registry, publish_turn};

use super::{
    GameError,
    model::{CashDocRef, CashEntry, TournamentDocRef, TournamentEntry},
};
use crate::{
    config::{AssetConfig, Config},
    history::StoredHand,
    notify::Topic,
    poker::{
        cash::{CashOut, CashTable},
        tournament::{Payout, Phase, Tournament},
    },
    store::{GameRevenue, HandRow, RevenueKind, StoreError},
};

/// A ledger movement between a player's balance and a game's escrow.
#[derive(Clone, Copy, Debug)]
pub(super) enum Move {
    /// Balance to escrow (buy-in, rebuy, entry fee).
    Debit(Uuid, u64),
    /// Escrow to balance without auto-withdraw (refund of an entry fee).
    Refund(Uuid, u64),
    /// Escrow to balance, queueing an auto-withdrawal if enabled (cash-out, prize).
    CashOut(Uuid, u64),
    /// Escrow to house revenue (rake, tournament fees).
    Revenue(u64),
    /// Chips a player put at risk in real money when a tournament started
    /// (the whole entry, fee included): turnover for the deposit play-through.
    Entered(Uuid, u64),
}

impl Move {
    fn order(&self) -> u8 {
        match self {
            Self::Debit(..) | Self::Entered(..) => 0,
            Self::Refund(..) | Self::CashOut(..) | Self::Revenue(..) => 1,
        }
    }

    /// The house's share of what a cash table just did: the growth of its
    /// rake counter since `before`.
    pub(super) fn rake(before: u64, table: &CashTable) -> Option<Move> {
        let taken = table.rake_taken().saturating_sub(before);
        (taken > 0).then_some(Move::Revenue(taken))
    }

    /// The house's share of what a tournament just did: the fees moved out of
    /// escrow since `before` (at the start).
    pub(super) fn fees(before: u64, tournament: &Tournament) -> Option<Move> {
        let taken = tournament.fees_collected().saturating_sub(before);
        (taken > 0).then_some(Move::Revenue(taken))
    }

    /// The entries of a tournament that just started (its phase left
    /// `before`): every entrant staked `buy_in` chips.
    pub(super) fn entries(before: Phase, tournament: &Tournament) -> Vec<Move> {
        if before != Phase::Registering
            || !matches!(tournament.phase(), Phase::Running | Phase::Finished)
        {
            return Vec::new();
        }
        let buy_in = tournament.buy_in();
        tournament
            .entrants()
            .map(|p| Move::Entered(p, buy_in))
            .collect()
    }

    pub(super) fn cash_outs(outs: Vec<CashOut>) -> impl Iterator<Item = Move> {
        outs.into_iter().map(|o| Move::CashOut(o.player, o.chips))
    }

    pub(super) fn prizes(payouts: Vec<Payout>) -> impl Iterator<Item = Move> {
        payouts
            .into_iter()
            .map(|p| Move::CashOut(p.player, p.chips))
    }

    pub(super) fn refunds(payouts: Vec<Payout>) -> impl Iterator<Item = Move> {
        payouts.into_iter().map(|p| Move::Refund(p.player, p.chips))
    }
}

/// A prepared change: the new state of one game (or its removal) plus the
/// ledger movements that must be committed with it.
pub(super) enum Staged {
    Cash(Box<CashEntry>, Vec<Move>),
    Tournament(Box<TournamentEntry>, Vec<Move>),
    CloseCash(Uuid),
    CloseTournament(Uuid),
}

/// The rows the history stores for hands that finished with a change.
fn hand_rows(hands: &[StoredHand]) -> Result<Vec<HandRow>, GameError> {
    hands
        .iter()
        .map(|h| {
            h.to_row()
                .map_err(|e| GameError::Internal(format!("serialize hand: {e}")))
        })
        .collect()
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String, GameError> {
    serde_json::to_string(value).map_err(|e| GameError::Internal(format!("serialize: {e}")))
}

fn next_revision(current: u64) -> Result<u64, GameError> {
    current
        .checked_add(1)
        .ok_or_else(|| GameError::Internal("revision overflow".into()))
}

impl Games {
    /// Commits `items` in one database transaction (ledger movements,
    /// snapshots, escrow checks, closings). Does not touch the registry.
    pub(super) fn commit(&self, items: &[Staged], now: u64) -> Result<(), GameError> {
        struct Prepared<'a> {
            item: &'a Staged,
            json: String,
            asset: Option<&'a AssetConfig>,
            /// Hands that finished with this change.
            hands: Vec<HandRow>,
        }
        let mut prepared = Vec::with_capacity(items.len());
        for item in items {
            let (json, asset, hands) = match item {
                Staged::Cash(e, _) => (
                    to_json(&CashDocRef {
                        meta: &e.meta,
                        table: &e.table,
                    })?,
                    Some(self.asset(&e.meta.asset)?),
                    hand_rows(&e.pending_hands)?,
                ),
                Staged::Tournament(e, _) => (
                    to_json(&TournamentDocRef {
                        meta: &e.meta,
                        tournament: &e.tournament,
                    })?,
                    Some(self.asset(&e.meta.asset)?),
                    hand_rows(&e.pending_hands)?,
                ),
                Staged::CloseCash(_) | Staged::CloseTournament(_) => {
                    (String::new(), None, Vec::new())
                }
            };
            prepared.push(Prepared {
                item,
                json,
                asset,
                hands,
            });
        }
        self.store.with_tx(|tx| {
            for p in &prepared {
                match (p.item, p.asset) {
                    (Staged::Cash(e, moves), Some(asset)) => GameWrite {
                        game: &e.id.to_string(),
                        source: RevenueSource::Cash(&e.pending_hands),
                        json: &p.json,
                        revision: e.revision,
                        asset,
                        moves,
                        escrow: e.table.chips_in_play(),
                    }
                    .apply(tx, &self.cfg, now)?,
                    (Staged::Tournament(e, moves), Some(asset)) => {
                        GameWrite {
                            game: &e.id.to_string(),
                            source: RevenueSource::Tournament(&e.tournament),
                            json: &p.json,
                            revision: e.revision,
                            asset,
                            moves,
                            escrow: e.tournament.chips_in_escrow(),
                        }
                        .apply(tx, &self.cfg, now)?;
                        // When the tournament ended decides when its hands'
                        // hole cards become public.
                        if e.tournament.phase() == Phase::Finished
                            && let Some(finished) = e.meta.ended_at
                        {
                            tx.mark_tournament_finished(&e.id.to_string(), finished)?;
                        }
                    }
                    (Staged::CloseCash(id) | Staged::CloseTournament(id), _) => {
                        tx.close_game(&id.to_string())?;
                    }
                    _ => return Err(StoreError::Invariant("staged game without asset".into())),
                }
                for hand in &p.hands {
                    tx.insert_hand(hand)?;
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Makes committed changes visible: swaps them into the registry and
    /// tells the WebSocket listeners which topics changed. Notification only
    /// marks dirty sets (see [`crate::notify`]), so it never blocks.
    pub(super) fn publish(&self, reg: &mut Registry, items: Vec<Staged>, now: u64) {
        let hub = self.store.hub();
        let account_changed = |player| hub.publish(&Topic::Account(player));
        for item in items {
            match item {
                Staged::Cash(e, moves) => {
                    hub.publish(&Topic::Table(e.id));
                    let old = reg.cash.get(&e.id);
                    let before = old.map(CashEntry::members).unwrap_or_default();
                    let after = e.members();
                    if old.is_none() || before.len() != after.len() {
                        reg.catalog.take();
                    }
                    reg.seats.change(e.id, &before, &after, account_changed);
                    publish_turn(
                        hub,
                        old.and_then(|o| o.table.turn_mark()),
                        e.table.turn_mark(),
                    );
                    let mut e = *e;
                    // The hands are in the history now.
                    e.pending_hands.clear();
                    let id = e.id;
                    reg.cash.insert(id, e);
                    let cash_outs = moves.iter().filter_map(|m| match *m {
                        Move::CashOut(player, chips) => Some((player, chips)),
                        _ => None,
                    });
                    self.record_cash_outs(reg, id, cash_outs, now);
                }
                Staged::Tournament(e, _) => {
                    hub.publish(&Topic::Tournament(e.id));
                    let old = reg.tournaments.get(&e.id);
                    if !old.is_some_and(|o| e.tournament.same_running_seats(&o.tournament)) {
                        let before = old.map(TournamentEntry::members).unwrap_or_default();
                        reg.seats
                            .change(e.id, &before, &e.members(), account_changed);
                    }
                    for table in e.tournament.changed_tables(e.revision) {
                        hub.publish(&Topic::TournamentTable(e.id, table));
                        publish_turn(
                            hub,
                            old.and_then(|o| o.tournament.turn_mark_at(table)),
                            e.tournament.turn_mark_at(table),
                        );
                    }
                    // A broken table no longer appears in the current list.
                    // Wake its subscribers once so they receive the closure.
                    if let Some(old) = old
                        && old.tournament.table_ids().len() > e.tournament.table_ids().len()
                    {
                        for table in old
                            .tournament
                            .table_ids()
                            .filter(|&id| e.tournament.table_revision(id).is_none())
                        {
                            hub.publish(&Topic::TournamentTable(e.id, table));
                        }
                    }
                    let registering = e.tournament.phase() == Phase::Registering;
                    reg.fair
                        .sync_entrants(e.id, registering, |p| e.tournament.contains(p));
                    let mut e = *e;
                    e.pending_hands.clear();
                    reg.tournaments.insert(e.id, e);
                }
                Staged::CloseCash(id) => {
                    hub.publish(&Topic::Table(id));
                    if let Some(e) = reg.cash.remove(&id) {
                        reg.catalog.take();
                        let before = e.members();
                        reg.seats
                            .change(id, &before, &BTreeMap::new(), account_changed);
                    }
                    reg.fair.drop_table(id);
                }
                Staged::CloseTournament(id) => {
                    hub.publish(&Topic::Tournament(id));
                    reg.fair.drop_tournament(id);
                    if let Some(e) = reg.tournaments.remove(&id) {
                        let before = e.members();
                        reg.seats
                            .change(id, &before, &BTreeMap::new(), account_changed);
                        for table in e.tournament.table_ids() {
                            hub.publish(&Topic::TournamentTable(id, table));
                        }
                    }
                }
            }
        }
        // Every game change can alter the lobby lists.
        hub.publish(&Topic::Lobby);
    }

    /// Commit, then publish; on error the registry is untouched.
    pub(super) fn apply(
        &self,
        reg: &mut Registry,
        item: Staged,
        now: u64,
    ) -> Result<(), GameError> {
        let items = vec![item];
        self.commit(&items, now)?;
        self.publish(reg, items, now);
        Ok(())
    }

    pub(super) fn mutate_cash<R>(
        &self,
        reg: &mut Registry,
        id: Uuid,
        now: u64,
        f: impl FnOnce(&mut CashEntry, &mut Vec<Move>) -> Result<(), GameError>,
        out: impl FnOnce(&Registry, &CashEntry) -> R,
    ) -> Result<R, GameError> {
        let mut entry = reg
            .cash
            .get(&id)
            .ok_or(GameError::NotFound("table"))?
            .clone();
        let mut moves = Vec::new();
        let rake_before = entry.table.rake_taken();
        f(&mut entry, &mut moves)?;
        moves.extend(Move::rake(rake_before, &entry.table));
        entry.revision = next_revision(entry.revision)?;
        entry.settle(now);
        self.apply(reg, Staged::Cash(Box::new(entry), moves), now)?;
        // After the commit, so the result reflects what the change recorded
        // (a leave creates an anti-ratholing memory the viewer must see).
        let entry = reg
            .cash
            .get(&id)
            .ok_or_else(|| GameError::Internal("table vanished after commit".into()))?;
        Ok(out(reg, entry))
    }

    pub(super) fn mutate_tournament<R>(
        &self,
        reg: &mut Registry,
        id: Uuid,
        now: u64,
        f: impl FnOnce(&mut TournamentEntry, &mut Vec<Move>) -> Result<(), GameError>,
        out: impl FnOnce(&TournamentEntry) -> R,
    ) -> Result<R, GameError> {
        let mut entry = reg
            .tournaments
            .get(&id)
            .ok_or(GameError::NotFound("tournament"))?
            .clone();
        let mut moves = Vec::new();
        let fees_before = entry.tournament.fees_collected();
        let phase_before = entry.tournament.phase();
        f(&mut entry, &mut moves)?;
        moves.extend(Move::fees(fees_before, &entry.tournament));
        moves.extend(Move::entries(phase_before, &entry.tournament));
        entry.revision = next_revision(entry.revision)?;
        entry.settle(now);
        let result = out(&entry);
        self.apply(reg, Staged::Tournament(Box::new(entry), moves), now)?;
        Ok(result)
    }
}

#[derive(Clone, Copy)]
enum RevenueSource<'a> {
    Cash(&'a [StoredHand]),
    Tournament(&'a Tournament),
}

/// Blinds and folded wagers count; chips handed back uncalled do not.
fn cash_weights(hand: &StoredHand) -> Result<Vec<(Uuid, u64)>, StoreError> {
    let mut chips = BTreeMap::<usize, u64>::new();
    for action in &hand.record.actions {
        let amount = chips.entry(action.seat).or_default();
        *amount = amount
            .checked_add(action.amount)
            .ok_or(StoreError::AmountTooLarge)?;
    }
    for returned in &hand.record.returns {
        let amount = chips.entry(returned.seat).or_default();
        *amount = amount
            .checked_sub(returned.amount)
            .ok_or_else(|| StoreError::Invariant("uncalled return exceeds contribution".into()))?;
    }
    Ok(hand
        .players
        .iter()
        .map(|p| (p.player, chips.get(&p.seat).copied().unwrap_or_default()))
        .collect())
}

/// Everything one committed game writes in the shared transaction.
struct GameWrite<'a> {
    game: &'a str,
    source: RevenueSource<'a>,
    /// The serialized snapshot.
    json: &'a str,
    revision: u64,
    asset: &'a AssetConfig,
    moves: &'a [Move],
    /// Chips the game must hold in escrow after the moves.
    escrow: u64,
}

impl GameWrite<'_> {
    /// Applies the ledger movements and revenue shares, upserts the snapshot
    /// and verifies the escrow.
    fn apply(self, tx: &crate::store::Tx<'_>, cfg: &Config, now: u64) -> Result<(), StoreError> {
        let Self {
            game,
            source,
            json,
            revision,
            asset,
            moves,
            escrow,
        } = self;
        let wt = &cfg.withdrawals;
        if let (RevenueSource::Cash(hands), true) = (source, asset.is_onchain()) {
            // What every player put into the pots of the finished hands counts
            // before anything is cashed out, so an automatic withdrawal sees it.
            for hand in hands {
                for (player, chips) in cash_weights(hand)? {
                    tx.add_turnover(&player.to_string(), &asset.id, chips, wt.playthrough_bps)?;
                }
            }
        }
        let mut ordered: Vec<&Move> = moves.iter().collect();
        ordered.sort_by_key(|m| m.order());
        for mv in ordered {
            match *mv {
                Move::Debit(p, n) => tx.game_debit(&p.to_string(), &asset.id, game, n, now)?,
                Move::Refund(p, n) => tx.game_credit(&p.to_string(), &asset.id, game, n, now)?,
                Move::CashOut(p, n) => {
                    if let Some(w) = tx.game_cash_out(&p.to_string(), asset, game, n, wt, now)? {
                        tracing::info!(withdrawal = %w.id, asset = %asset.id, chips = w.chips, "auto-withdrawal queued");
                    }
                }
                Move::Entered(p, n) => {
                    if asset.is_onchain() {
                        tx.add_turnover(&p.to_string(), &asset.id, n, wt.playthrough_bps)?;
                    }
                }
                Move::Revenue(n) => match source {
                    RevenueSource::Cash(hands) => {
                        let mut remaining = n;
                        for hand in hands.iter().filter(|h| h.record.rake > 0) {
                            let rake = hand.record.rake;
                            remaining = remaining.checked_sub(rake).ok_or_else(|| {
                                StoreError::Invariant("hand rake exceeds table rake".into())
                            })?;
                            tx.share_game_revenue(
                                GameRevenue {
                                    game,
                                    asset,
                                    kind: RevenueKind::Rake,
                                    gross: rake,
                                    weights: &cash_weights(hand)?,
                                },
                                &cfg.referrals,
                                now,
                            )?;
                        }
                        if remaining != 0 {
                            return Err(StoreError::Invariant("missing raked hand".into()));
                        }
                    }
                    RevenueSource::Tournament(t) => {
                        let weights: Vec<_> = t.entrants().map(|p| (p, t.fee())).collect();
                        tx.share_game_revenue(
                            GameRevenue {
                                game,
                                asset,
                                kind: RevenueKind::TournamentFee,
                                gross: n,
                                weights: &weights,
                            },
                            &cfg.referrals,
                            now,
                        )?;
                    }
                },
            }
        }
        let kind = match source {
            RevenueSource::Cash(_) => KIND_TABLE,
            RevenueSource::Tournament(_) => KIND_TOURNAMENT,
        };
        tx.upsert_snapshot(game, kind, json, revision, now)?;
        tx.check_escrow(game, escrow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        history::HandOrigin,
        poker::{
            CompletedHand,
            engine::{Action, Hand},
        },
    };

    #[test]
    fn rake_weights_include_folded_blinds_but_not_uncalled_raises() {
        let mut hand = Hand::new(&[1000; 3], 0, 5, 10).unwrap();
        hand.act(0, Action::Raise { to: 300 }).unwrap();
        hand.act(1, Action::Fold).unwrap();
        hand.act(2, Action::Fold).unwrap();
        let players = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let stored = StoredHand::new(
            HandOrigin {
                table: Some(Uuid::new_v4()),
                tournament: None,
                asset: "eth",
            },
            CompletedHand {
                id: Uuid::new_v4(),
                number: 1,
                table: None,
                started_at: 1,
                ended_at: 2,
                players: players.into_iter().map(Some).collect(),
                record: hand.record().unwrap(),
            },
            &BTreeMap::new(),
        );
        assert_eq!(
            cash_weights(&stored).unwrap(),
            [(players[0], 10), (players[1], 5), (players[2], 10)]
        );
    }
}

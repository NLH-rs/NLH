//! Which games a player sits in, so that "my seats" costs the number of the
//! player's own seats and not the number of games.
//!
//! The index lives in the [`Registry`](super::registry::Registry) and has one
//! writer: `Games::publish`, the single place where a committed game replaces
//! its previous state in the registry. It records the *difference* of the
//! game's [`Membership`] map before and after, so every path that seats,
//! moves, busts or removes a player (join, leave, rebuy flows, timeouts,
//! tournament start, balancing, table breaks, finishing, closing, deleting)
//! is covered by construction, with no per-operation bookkeeping to forget.
//! On start-up it is rebuilt from the loaded games. [`SeatIndex::verify`]
//! recomputes it from scratch for tests and diagnostics.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use uuid::Uuid;

use super::model::{CashEntry, Membership, TournamentEntry};

/// The games one player is a member of.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Seats {
    /// Cash tables with a seat of the player.
    pub cash: BTreeSet<Uuid>,
    /// Tournament -> current table (None while registering).
    pub tournaments: BTreeMap<Uuid, Option<u32>>,
}

/// player -> games, see the [module documentation](self).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct SeatIndex {
    players: HashMap<Uuid, Seats>,
}

impl SeatIndex {
    /// The games `player` is a member of.
    pub fn of(&self, player: Uuid) -> Option<&Seats> {
        self.players.get(&player)
    }

    /// Number of players with at least one membership.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.players.len()
    }

    /// Apply the same delta to the index and to account notifications. Moves
    /// and leave flags change what a player sees even if they remain seated.
    pub fn change(
        &mut self,
        game: Uuid,
        before: &BTreeMap<Uuid, Membership>,
        after: &BTreeMap<Uuid, Membership>,
        mut changed: impl FnMut(Uuid),
    ) {
        for (player, membership) in before {
            if after.contains_key(player) {
                continue;
            }
            if let Some(seats) = self.players.get_mut(player) {
                match membership {
                    Membership::Seat { .. } => {
                        seats.cash.remove(&game);
                    }
                    Membership::Entrant { .. } => {
                        seats.tournaments.remove(&game);
                    }
                }
                if seats.cash.is_empty() && seats.tournaments.is_empty() {
                    self.players.remove(player);
                }
            }
            changed(*player);
        }
        for (player, membership) in after {
            if before.get(player) == Some(membership) {
                continue;
            }
            let seats = self.players.entry(*player).or_default();
            match membership {
                Membership::Seat { .. } => {
                    seats.cash.insert(game);
                }
                Membership::Entrant { table, .. } => {
                    seats.tournaments.insert(game, *table);
                }
            }
            changed(*player);
        }
    }

    /// Builds the index of the given games from scratch.
    pub fn build<'a>(
        cash: impl IntoIterator<Item = &'a CashEntry>,
        tournaments: impl IntoIterator<Item = &'a TournamentEntry>,
    ) -> Self {
        let mut index = Self::default();
        let none = BTreeMap::new();
        for e in cash {
            index.change(e.id, &none, &e.members(), |_| {});
        }
        for e in tournaments {
            index.change(e.id, &none, &e.members(), |_| {});
        }
        index
    }

    /// Checks the index against a recomputation from the games themselves.
    pub fn verify<'a>(
        &self,
        cash: impl IntoIterator<Item = &'a CashEntry>,
        tournaments: impl IntoIterator<Item = &'a TournamentEntry>,
    ) -> Result<(), String> {
        let fresh = Self::build(cash, tournaments);
        if *self == fresh {
            return Ok(());
        }
        let stale = self
            .players
            .keys()
            .chain(fresh.players.keys())
            .find(|p| self.players.get(*p) != fresh.players.get(*p));
        Err(format!(
            "seat index out of sync for player {stale:?}: kept {:?}, recomputed {:?}",
            stale.and_then(|p| self.players.get(p)),
            stale.and_then(|p| fresh.players.get(p)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poker::tournament::Phase;

    fn seat(n: usize) -> Membership {
        Membership::Seat {
            seat: n,
            leaving: false,
        }
    }

    fn members(players: &[(u128, Membership)]) -> BTreeMap<Uuid, Membership> {
        players
            .iter()
            .map(|(p, m)| (Uuid::from_u128(*p), *m))
            .collect()
    }

    #[test]
    fn follows_joins_leaves_and_closing_of_each_game_kind() {
        let mut index = SeatIndex::default();
        let (t1, t2, tour) = (
            Uuid::from_u128(101),
            Uuid::from_u128(102),
            Uuid::from_u128(201),
        );
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        index.change(
            t1,
            &members(&[]),
            &members(&[(1, seat(0)), (2, seat(1))]),
            |_| {},
        );
        index.change(t2, &members(&[]), &members(&[(1, seat(3))]), |_| {});
        let running = |table| Membership::Entrant {
            phase: Phase::Running,
            table,
        };
        index.change(
            tour,
            &members(&[]),
            &members(&[(1, running(Some(1)))]),
            |_| {},
        );
        let seats = index.of(a).expect("a is seated");
        assert_eq!(seats.cash, BTreeSet::from([t1, t2]));
        assert_eq!(seats.tournaments, BTreeMap::from([(tour, Some(1))]));
        assert_eq!(index.of(b).expect("b").cash, BTreeSet::from([t1]));

        // A move inside a game or a flag change keeps the membership.
        let mut changed = Vec::new();
        index.change(
            tour,
            &members(&[(1, running(Some(1)))]),
            &members(&[(1, running(Some(2)))]),
            |id| changed.push(id),
        );
        index.change(
            t1,
            &members(&[(1, seat(0)), (2, seat(1))]),
            &members(&[
                (
                    1,
                    Membership::Seat {
                        seat: 0,
                        leaving: true,
                    },
                ),
                (2, seat(1)),
            ]),
            |id| changed.push(id),
        );
        assert_eq!(changed, [a, a], "only the mover and the leaving seat");
        assert_eq!(index.of(a).unwrap().tournaments[&tour], Some(2));
        assert_eq!(index.of(a).expect("a").cash.len(), 2);

        // Leaving, busting and closing remove exactly their own entries.
        index.change(
            t1,
            &members(&[(1, seat(0)), (2, seat(1))]),
            &members(&[]),
            |_| {},
        );
        assert_eq!(index.of(a).expect("a").cash, BTreeSet::from([t2]));
        assert!(index.of(b).is_none(), "an empty entry is dropped");
        index.change(
            tour,
            &members(&[(1, running(Some(2)))]),
            &members(&[]),
            |_| {},
        );
        index.change(t2, &members(&[(1, seat(3))]), &members(&[]), |_| {});
        assert_eq!(index.len(), 0);
    }
}

//! Who may sit in a table's voice room (see [`crate::voice`]).

use uuid::Uuid;

use super::{GameError, registry::Games};

/// A table whose players share one voice room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoiceRoom {
    /// A cash table.
    Cash(Uuid),
    /// One table of a tournament.
    Tournament(Uuid, u32),
}

impl Games {
    /// The asset of `room`'s game when `player` is seated there (cash) or an
    /// alive entrant of that tournament table; `Ok(None)` when they are not.
    /// `NotFound` when the table or tournament does not exist.
    ///
    /// Takes the registry lock, so async callers go through `spawn_blocking`.
    pub fn voice_asset(&self, room: VoiceRoom, player: Uuid) -> Result<Option<String>, GameError> {
        let reg = self.lock();
        match room {
            VoiceRoom::Cash(id) => {
                let e = reg.cash.get(&id).ok_or(GameError::NotFound("table"))?;
                Ok(e.table.seat_of(player).map(|_| e.meta.asset.clone()))
            }
            VoiceRoom::Tournament(id, table) => {
                let e = reg
                    .tournaments
                    .get(&id)
                    .ok_or(GameError::NotFound("tournament"))?;
                let here = reg
                    .seats
                    .of(player)
                    .is_some_and(|s| s.tournaments.get(&id) == Some(&Some(table)));
                Ok(here.then(|| e.meta.asset.clone()))
            }
        }
    }
}

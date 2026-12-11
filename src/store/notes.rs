//! Private player notes: what an account remembers about another player.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{CachedSql, Result, StoreError, Tx, to_i64, to_u64};
use crate::config::AccountsConfig;

/// The colour labels a note may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteLabel {
    /// Red.
    Red,
    /// Orange.
    Orange,
    /// Yellow.
    Yellow,
    /// Green.
    Green,
    /// Blue.
    Blue,
    /// Purple.
    Purple,
}

impl NoteLabel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
        }
    }

    fn parse(text: &str) -> Result<Self> {
        [
            Self::Red,
            Self::Orange,
            Self::Yellow,
            Self::Green,
            Self::Blue,
            Self::Purple,
        ]
        .into_iter()
        .find(|l| l.as_str() == text)
        .ok_or_else(|| StoreError::Invariant(format!("unknown note label {text:?} in database")))
    }
}

/// A note about a player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    /// The player the note is about (account id).
    pub player: String,
    /// That player's current display name.
    pub name: String,
    /// The note; may be empty when there is a label.
    pub text: String,
    /// The colour label, if any.
    pub label: Option<NoteLabel>,
    /// When the note last changed, Unix ms.
    pub updated_at: u64,
}

impl Tx<'_> {
    /// All of `account`'s notes, most recently changed first.
    pub fn notes(&self, account: &str) -> Result<Vec<Note>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT n.player, a.name, n.text, n.label, n.updated_at
               FROM player_notes n JOIN accounts a ON a.id = n.player
              WHERE n.account = ?1 ORDER BY n.updated_at DESC, n.player",
        )?;
        let rows = stmt.query_map([account], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.map(|row| {
            let (player, name, text, label, updated_at): (_, _, _, Option<String>, i64) = row?;
            Ok(Note {
                player,
                name,
                text,
                label: label.as_deref().map(NoteLabel::parse).transpose()?,
                updated_at: to_u64(updated_at)?,
            })
        })
        .collect()
    }

    /// Sets `account`'s note about `player`. Without text and label the note
    /// is deleted instead (`Ok(None)`). Fails with `UnknownPlayer` for an
    /// unknown `player`, `Invalid` for yourself or an overlong text, and
    /// `NotesLimit` when a new note would exceed `limits.max_notes`.
    pub fn set_note(
        &self,
        account: &str,
        player: &str,
        text: &str,
        label: Option<NoteLabel>,
        limits: &AccountsConfig,
        now: u64,
    ) -> Result<Option<Note>> {
        self.check_noteworthy(account, player)?;
        if text.len() > limits.max_note_bytes {
            return Err(StoreError::Invalid(format!(
                "text must be at most {} bytes",
                limits.max_note_bytes
            )));
        }
        let text = if text.trim().is_empty() { "" } else { text };
        if text.is_empty() && label.is_none() {
            self.delete_note(account, player)?;
            return Ok(None);
        }
        let exists = self
            .conn()
            .query_row_cached(
                "SELECT 1 FROM player_notes WHERE account = ?1 AND player = ?2",
                [account, player],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            let count: i64 = self.conn().query_row_cached(
                "SELECT COUNT(*) FROM player_notes WHERE account = ?1",
                [account],
                |r| r.get(0),
            )?;
            if to_u64(count)? >= limits.max_notes {
                return Err(StoreError::NotesLimit(limits.max_notes));
            }
        }
        self.conn().execute_cached(
            "INSERT INTO player_notes (account, player, text, label, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account, player)
             DO UPDATE SET text = excluded.text, label = excluded.label, updated_at = excluded.updated_at",
            params![account, player, text, label.map(NoteLabel::as_str), to_i64(now)?],
        )?;
        Ok(self
            .notes(account)?
            .into_iter()
            .find(|n| n.player == player))
    }

    /// Deletes `account`'s note about `player`, if there is one.
    pub fn delete_note(&self, account: &str, player: &str) -> Result<()> {
        self.check_noteworthy(account, player)?;
        self.conn().execute_cached(
            "DELETE FROM player_notes WHERE account = ?1 AND player = ?2",
            [account, player],
        )?;
        Ok(())
    }

    /// A note needs another, existing player.
    fn check_noteworthy(&self, account: &str, player: &str) -> Result<()> {
        if account == player {
            return Err(StoreError::Invalid(
                "you cannot add a note about yourself".into(),
            ));
        }
        self.account(player)?.ok_or(StoreError::UnknownPlayer)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::fixtures::*;

    #[test]
    fn notes_are_private_bounded_and_deletable() {
        let s = store();
        let limits = AccountsConfig {
            max_notes: 2,
            max_note_bytes: 10,
            ..AccountsConfig::default()
        };
        let (me, a, b, c) = (
            account(&s, "me"),
            account(&s, "ann"),
            account(&s, "bob"),
            account(&s, "cy"),
        );
        let set = |who: &str, about: &str, text: &str, label| {
            s.with_tx(|tx| tx.set_note(who, about, text, label, &limits, 5))
        };
        let note = set(&me.id, &a.id, "tight", Some(NoteLabel::Green))
            .unwrap()
            .expect("stored");
        assert_eq!((note.name.as_str(), note.text.as_str()), ("ann", "tight"));
        assert_eq!(note.label, Some(NoteLabel::Green));
        set(&me.id, &b.id, "", Some(NoteLabel::Red)).unwrap();
        // Replacing is not adding, a third player exceeds the limit.
        set(&me.id, &a.id, "loose", None).unwrap();
        assert!(matches!(
            set(&me.id, &c.id, "x", None),
            Err(StoreError::NotesLimit(2))
        ));
        assert!(matches!(
            set(&me.id, &a.id, "way too long text", None),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            set(&me.id, &me.id, "x", None),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            set(&me.id, "nobody", "x", None),
            Err(StoreError::UnknownPlayer)
        ));
        // Other accounts see nothing of mine.
        assert!(s.with_read(|tx| tx.notes(&a.id)).unwrap().is_empty());
        let mine = s.with_read(|tx| tx.notes(&me.id)).unwrap();
        assert_eq!(mine.len(), 2);
        // Empty text without a label deletes.
        assert_eq!(set(&me.id, &a.id, "  ", None).unwrap(), None);
        assert_eq!(s.with_read(|tx| tx.notes(&me.id)).unwrap().len(), 1);
        s.with_tx(|tx| tx.delete_note(&me.id, &b.id)).unwrap();
        s.with_tx(|tx| tx.delete_note(&me.id, &b.id)).unwrap();
        assert!(s.with_read(|tx| tx.notes(&me.id)).unwrap().is_empty());
        assert!(matches!(
            s.with_tx(|tx| tx.delete_note(&me.id, "nobody")),
            Err(StoreError::UnknownPlayer)
        ));
    }
}

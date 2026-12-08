-- Unique player names, private player notes and the hand history.

-- Names are unique case-insensitively. `name_key` is the normalized name (see
-- `store::name_key`: trimmed, Unicode-lowercased, inner whitespace collapsed);
-- the unique index is the source of truth, so two sign-ups racing for one
-- name cannot both succeed. SQLite cannot lowercase Unicode, so right after
-- this script the migration runner fills `name_key` of the existing accounts
-- in Rust (`store::accounts::backfill_name_keys`): the oldest account keeps a
-- contested name, later ones get `-` and a few characters of their id
-- appended. Until then existing rows hold '', which the partial index ignores;
-- afterwards the triggers below keep every row keyed.
ALTER TABLE accounts ADD COLUMN name_key TEXT NOT NULL DEFAULT '';

CREATE UNIQUE INDEX accounts_name_key ON accounts(name_key) WHERE name_key <> '';

CREATE TRIGGER accounts_name_key_required BEFORE INSERT ON accounts
WHEN NEW.name_key = ''
BEGIN SELECT RAISE(ABORT, 'accounts.name_key is required'); END;

CREATE TRIGGER accounts_name_key_kept BEFORE UPDATE OF name_key ON accounts
WHEN NEW.name_key = ''
BEGIN SELECT RAISE(ABORT, 'accounts.name_key is required'); END;

-- What `account` privately remembers about `player`. A note has text, a colour
-- label, or both; clearing both deletes the row.
CREATE TABLE player_notes (
    account    TEXT NOT NULL REFERENCES accounts(id),
    player     TEXT NOT NULL REFERENCES accounts(id),
    text       TEXT NOT NULL,
    label      TEXT CHECK (label IS NULL OR label IN ('red', 'orange', 'yellow', 'green', 'blue', 'purple')),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (account, player),
    CHECK (account <> player),
    CHECK (text <> '' OR label IS NOT NULL)
) STRICT, WITHOUT ROWID;

-- Finished hands, written in the transaction that commits the game they were
-- played in. `detail` is the JSON document of `history::StoredHand` (including
-- hole cards: what a viewer sees is decided when the hand is read).
-- A hand is either a cash hand (`game` = the table id) or a tournament hand
-- (`tournament` and `table_number`).
CREATE TABLE hands (
    id           TEXT PRIMARY KEY NOT NULL,
    game         TEXT,
    tournament   TEXT,
    table_number INTEGER,
    hand_number  INTEGER NOT NULL,
    asset        TEXT NOT NULL,
    started_at   INTEGER NOT NULL,
    ended_at     INTEGER NOT NULL,
    detail       TEXT NOT NULL,
    CHECK ((game IS NULL) <> (tournament IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX hands_recent ON hands(ended_at DESC, id DESC);
CREATE INDEX hands_game ON hands(game, ended_at DESC, id DESC) WHERE game IS NOT NULL;
CREATE INDEX hands_tournament ON hands(tournament, ended_at DESC, id DESC) WHERE tournament IS NOT NULL;

-- Who was dealt into which hand, for per-player history. `ended_at` repeats
-- the hand's so a player's list is one index range scan.
CREATE TABLE hand_players (
    hand     TEXT NOT NULL REFERENCES hands(id),
    player   TEXT NOT NULL,
    ended_at INTEGER NOT NULL,
    PRIMARY KEY (player, ended_at, hand)
) STRICT, WITHOUT ROWID;

CREATE INDEX hand_players_hand ON hand_players(hand);

-- When a tournament finished: its hands' cards become public a while later.
CREATE TABLE tournament_results (
    tournament  TEXT PRIMARY KEY NOT NULL,
    finished_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

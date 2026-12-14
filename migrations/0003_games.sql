-- Game state and history: persisted tables and tournaments, finished hands.

-- Authoritative persisted game state (tables and tournaments), one JSON document each.
CREATE TABLE game_snapshots (
    id         TEXT PRIMARY KEY NOT NULL,
    kind       TEXT NOT NULL,
    json       TEXT NOT NULL,
    revision   INTEGER NOT NULL CHECK (revision >= 0),
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX game_snapshots_kind ON game_snapshots(kind);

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

-- Lifetime public action counts, updated in the hand's commit. Profile
-- reads need only one primary-key lookup, not a scan of the hand history.
CREATE TABLE player_stats (
    player      TEXT PRIMARY KEY NOT NULL,
    hands       INTEGER NOT NULL CHECK (hands > 0),
    vpip        INTEGER NOT NULL CHECK (vpip BETWEEN 0 AND hands),
    pfr         INTEGER NOT NULL CHECK (pfr BETWEEN 0 AND vpip),
    aggressive  INTEGER NOT NULL CHECK (aggressive >= 0),
    decisions   INTEGER NOT NULL CHECK (decisions >= aggressive)
) STRICT, WITHOUT ROWID;

-- When a tournament finished: its hands' cards become public a while later.
CREATE TABLE tournament_results (
    tournament  TEXT PRIMARY KEY NOT NULL,
    finished_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

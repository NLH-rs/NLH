-- Authoritative persisted game state (tables and tournaments), one JSON document each.

CREATE TABLE game_snapshots (
    id         TEXT PRIMARY KEY NOT NULL,
    kind       TEXT NOT NULL,
    json       TEXT NOT NULL,
    revision   INTEGER NOT NULL CHECK (revision >= 0),
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX game_snapshots_kind ON game_snapshots(kind);

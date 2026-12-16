-- Derived index, rebuilt from finished hands in the migration transaction.
DROP TABLE hand_players;
CREATE TABLE hand_players (
    hand       TEXT NOT NULL REFERENCES hands(id),
    player     TEXT NOT NULL,
    ended_at   INTEGER NOT NULL,
    asset      TEXT NOT NULL,
    tournament INTEGER NOT NULL,
    agent_only INTEGER NOT NULL,
    net_bb     REAL NOT NULL,
    PRIMARY KEY (player, ended_at, hand)
) STRICT, WITHOUT ROWID;

CREATE INDEX hand_players_hand ON hand_players(hand);
CREATE INDEX hand_players_time ON hand_players(ended_at);
CREATE INDEX hand_players_agent_time ON hand_players(ended_at) WHERE agent_only = 1;

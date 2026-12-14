-- Rebuilt from finished hands in this same transaction. Both documents are
-- public counters/context only; no card data is needed on a profile read.
DROP TABLE player_stats;
CREATE TABLE player_stats (
    player TEXT NOT NULL,
    context TEXT NOT NULL,
    counters TEXT NOT NULL,
    PRIMARY KEY (player, context)
) STRICT, WITHOUT ROWID;

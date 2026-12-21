-- Scoped hand pages read one owner's attributed hands in cursor order.
CREATE INDEX hand_players_owner_key_time ON hand_players(player, agent_key, ended_at, hand, asset)
    WHERE agent_key IS NOT NULL;

-- Same lifetime and context counters as player_stats, partitioned by exact
-- owner and internal key. Publication and consent are checked on public reads.
-- Like hand_players.agent_key, this is historical and has no key foreign key.
CREATE TABLE benchmark_key_stats (
    player    TEXT NOT NULL,
    agent_key TEXT NOT NULL,
    context   TEXT NOT NULL,
    counters  TEXT NOT NULL,
    PRIMARY KEY (player, agent_key, context)
) STRICT, WITHOUT ROWID;

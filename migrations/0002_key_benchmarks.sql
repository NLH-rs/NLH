-- Separate public identity and opt-in label; existing keys stay private.
ALTER TABLE agent_keys ADD COLUMN benchmark_id TEXT;
ALTER TABLE agent_keys ADD COLUMN benchmark_label TEXT;
ALTER TABLE agent_keys ADD COLUMN benchmark_name_key TEXT;
CREATE UNIQUE INDEX agent_keys_benchmark_id ON agent_keys(benchmark_id)
    WHERE benchmark_id IS NOT NULL;

-- The key must have made all accepted decisions for this player in the hand.
-- No foreign key: revocation hides the benchmark without rewriting history.
ALTER TABLE hand_players ADD COLUMN agent_key TEXT;
CREATE INDEX hand_players_key_time ON hand_players(agent_key, ended_at)
    WHERE agent_key IS NOT NULL;

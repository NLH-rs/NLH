-- Publishing an alias alone never disclosed the owning account.
ALTER TABLE agent_keys ADD COLUMN benchmark_profile INTEGER NOT NULL DEFAULT 0
    CHECK (benchmark_profile IN (0, 1) AND (benchmark_profile = 0 OR benchmark_label IS NOT NULL));

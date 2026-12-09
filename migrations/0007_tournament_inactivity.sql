-- Tournaments stop dealing when nobody acts for a while and split the
-- remaining prizes (see `poker::tournament`). Every stored tournament gets
-- the policy as a field of its snapshot: the default of
-- `[tournaments] inactivity_timeout_secs` (900 seconds), no activity yet (a
-- running tournament starts its window at its next deal) and not finished by
-- inactivity. The policy of a tournament never changes after this; new
-- tournaments take it from the configuration when they are created.
UPDATE game_snapshots
SET json = json_set(
        json,
        '$.tournament.inactivity_timeout_secs', 900,
        '$.tournament.last_activity_at', NULL,
        '$.tournament.finished_inactive', json('false')
    )
WHERE kind = 'tournament'
  AND json_type(json, '$.tournament.inactivity_timeout_secs') IS NULL;

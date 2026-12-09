-- Agent keys: scoped credentials an owner hands to an AI agent. A key acts as
-- its account for playing (seats, actions, notes, hand history) but can never
-- touch money settings; the API enforces that scope (`api::auth::OwnerAuthed`).
-- Like account tokens, only the SHA-256 of the key is stored.
CREATE TABLE agent_keys (
    id           TEXT PRIMARY KEY NOT NULL,
    account      TEXT NOT NULL REFERENCES accounts(id),
    name         TEXT NOT NULL,
    token_hash   BLOB NOT NULL UNIQUE CHECK (length(token_hash) = 32),
    created_at   INTEGER NOT NULL,
    -- Refreshed at most once a minute (see `Tx::agent_key_auth`).
    last_used_at INTEGER
) STRICT, WITHOUT ROWID;

CREATE INDEX agent_keys_account ON agent_keys(account, created_at, id);

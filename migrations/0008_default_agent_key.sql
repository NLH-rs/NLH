-- The default agent key: every account gets one key that the owner can see
-- again without the server storing it. Its secret is derived from the account
-- token (see `store::agent_keys`), so only its SHA-256 is stored, like any
-- other key; `is_default` marks the row so that the owner's request can
-- re-derive it, and a rotation of the account token re-derives the hash.
ALTER TABLE agent_keys ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0
    CHECK (is_default IN (0, 1));

-- At most one default key per account.
CREATE UNIQUE INDEX agent_keys_default ON agent_keys(account) WHERE is_default = 1;

-- Set when the owner revokes the default key: it is never provisioned again.
-- Accounts that have neither a default key nor this flag get one on their
-- next owner request (the server needs the plaintext token to derive it).
ALTER TABLE accounts ADD COLUMN default_agent_key_dismissed INTEGER NOT NULL DEFAULT 0
    CHECK (default_agent_key_dismissed IN (0, 1));

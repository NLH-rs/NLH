-- One Payroof deposit address per account and the idempotent deposit receipts.

CREATE TABLE deposit_addresses (
    account    TEXT PRIMARY KEY NOT NULL REFERENCES accounts(id),
    address    TEXT NOT NULL UNIQUE,
    reference  TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE receipts (
    transfer   TEXT PRIMARY KEY NOT NULL,
    account    TEXT NOT NULL REFERENCES accounts(id),
    asset      TEXT NOT NULL,
    amount     TEXT NOT NULL,   -- base units, decimal
    chips      INTEGER NOT NULL CHECK (chips >= 0),
    dust       TEXT NOT NULL,   -- base units not convertible to whole chips
    tx         TEXT NOT NULL,
    block      INTEGER NOT NULL,
    block_hash TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    -- A deposit that cannot be credited (it would overflow the balance) is
    -- recorded as rejected, with the reason, so the event is never lost or
    -- retried forever. Rejected receipts credit nothing (chips = 0, no journal row).
    status     TEXT NOT NULL DEFAULT 'credited' CHECK (status IN ('credited', 'rejected')),
    reason     TEXT,
    CHECK ((status = 'rejected') = (reason IS NOT NULL)),
    CHECK (status = 'credited' OR (chips = 0 AND dust = '0'))
) STRICT;

CREATE INDEX receipts_account ON receipts(account, created_at);
CREATE INDEX receipts_status ON receipts(status, created_at);

CREATE TRIGGER receipts_no_update BEFORE UPDATE ON receipts
BEGIN SELECT RAISE(ABORT, 'receipts are append-only'); END;

CREATE TRIGGER receipts_no_delete BEFORE DELETE ON receipts
BEGIN SELECT RAISE(ABORT, 'receipts are append-only'); END;

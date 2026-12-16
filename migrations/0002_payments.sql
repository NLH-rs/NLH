-- Payments: deposits and withdrawals.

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

-- Withdrawals with a status machine, and the payout nonce counter of every chain.
-- pending -> signed -> broadcast -> confirmed
-- pending -> cancelled | failed ; signed/broadcast -> failed ; signed -> confirmed
-- The hold (journal 'withdrawal_hold') is created on insert and returned
-- ('withdrawal_refund') when the row becomes cancelled or failed. When the row
-- becomes confirmed, its fee is booked as house revenue ('withdrawal_fee').

CREATE TABLE withdrawals (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    id         TEXT NOT NULL UNIQUE,
    account    TEXT NOT NULL REFERENCES accounts(id),
    asset      TEXT NOT NULL,
    chain      INTEGER NOT NULL CHECK (chain > 0),   -- EIP-155 id the payout is sent on
    chips      INTEGER NOT NULL CHECK (chips > 0),
    fee        INTEGER NOT NULL CHECK (fee >= 0),
    amount     TEXT NOT NULL,   -- base units sent, decimal
    address    TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'pending' CHECK (status IN (
                   'pending', 'signed', 'broadcast', 'confirmed', 'failed', 'cancelled')),
    nonce      INTEGER CHECK (nonce IS NULL OR nonce >= 0),
    raw_tx     TEXT,
    tx_hash    TEXT UNIQUE,
    error      TEXT,
    block      INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK (status NOT IN ('pending', 'cancelled')
           OR (nonce IS NULL AND raw_tx IS NULL AND tx_hash IS NULL)),
    CHECK (status NOT IN ('signed', 'broadcast', 'confirmed')
           OR (nonce IS NOT NULL AND raw_tx IS NOT NULL AND tx_hash IS NOT NULL))
) STRICT;

-- The hot wallet has an independent nonce sequence on every chain.
CREATE UNIQUE INDEX withdrawals_nonce ON withdrawals(chain, nonce) WHERE nonce IS NOT NULL;
CREATE INDEX withdrawals_status ON withdrawals(status, seq);
CREATE INDEX withdrawals_chain_status ON withdrawals(chain, status, seq);
CREATE INDEX withdrawals_account ON withdrawals(account, seq);
-- Payouts per period for the operator dashboard (by confirmation time).
CREATE INDEX withdrawals_confirmed ON withdrawals(updated_at) WHERE status = 'confirmed';

CREATE TABLE payout_nonces (
    chain INTEGER PRIMARY KEY NOT NULL CHECK (chain > 0),
    next  INTEGER NOT NULL CHECK (next >= 0)
) STRICT;

CREATE TRIGGER withdrawals_no_delete BEFORE DELETE ON withdrawals
BEGIN SELECT RAISE(ABORT, 'withdrawals are never deleted'); END;

CREATE TRIGGER withdrawals_insert_pending BEFORE INSERT ON withdrawals
WHEN NEW.status <> 'pending'
BEGIN SELECT RAISE(ABORT, 'withdrawals start as pending'); END;

CREATE TRIGGER withdrawals_immutable BEFORE UPDATE OF
    seq, id, account, asset, chain, chips, fee, amount, address, created_at ON withdrawals
BEGIN SELECT RAISE(ABORT, 'withdrawal terms are immutable'); END;

CREATE TRIGGER withdrawals_signed_immutable BEFORE UPDATE OF nonce, raw_tx, tx_hash ON withdrawals
WHEN OLD.raw_tx IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'signed transaction is immutable'); END;

CREATE TRIGGER withdrawals_status_machine BEFORE UPDATE OF status ON withdrawals
WHEN NOT (OLD.status = NEW.status
       OR (OLD.status = 'pending'   AND NEW.status IN ('signed', 'cancelled', 'failed'))
       OR (OLD.status = 'signed'    AND NEW.status IN ('broadcast', 'confirmed', 'failed'))
       OR (OLD.status = 'broadcast' AND NEW.status IN ('confirmed', 'failed')))
BEGIN SELECT RAISE(ABORT, 'invalid withdrawal status transition'); END;

CREATE TRIGGER withdrawals_hold AFTER INSERT ON withdrawals
BEGIN
    INSERT INTO journal (account, asset, kind, delta, ref, created_at)
    VALUES (NEW.account, NEW.asset, 'withdrawal_hold', -(NEW.chips + NEW.fee), NEW.id, NEW.created_at);
END;

CREATE TRIGGER withdrawals_refund AFTER UPDATE OF status ON withdrawals
WHEN NEW.status IN ('cancelled', 'failed') AND OLD.status NOT IN ('cancelled', 'failed')
BEGIN
    INSERT INTO journal (account, asset, kind, delta, ref, created_at)
    VALUES (NEW.account, NEW.asset, 'withdrawal_refund', NEW.chips + NEW.fee, NEW.id, NEW.updated_at);
END;

-- The fee of a confirmed withdrawal stays with the house: book it, in the same
-- statement that confirms the withdrawal, as revenue.
CREATE TRIGGER withdrawals_fee_revenue AFTER UPDATE OF status ON withdrawals
WHEN NEW.status = 'confirmed' AND OLD.status <> 'confirmed' AND NEW.fee > 0
BEGIN
    INSERT INTO revenue (asset, kind, chips, ref, created_at)
    VALUES (NEW.asset, 'withdrawal_fee', NEW.fee, NEW.id, NEW.updated_at);
END;

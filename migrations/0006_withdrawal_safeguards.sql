-- Withdrawal safeguards: a withdrawal delay (available_at), a new-payout-address
-- delay (payout_addresses) and the deposit play-through (playthrough).

-- Unix ms: the payout worker takes a pending withdrawal only from then on.
-- SQLite cannot add a CHECK across columns here, so a trigger enforces
-- available_at >= created_at for new rows. Existing withdrawals are available
-- immediately.
ALTER TABLE withdrawals ADD COLUMN available_at INTEGER NOT NULL DEFAULT 0;
UPDATE withdrawals SET available_at = created_at;

CREATE TRIGGER withdrawals_available_at BEFORE INSERT ON withdrawals
WHEN NEW.available_at < NEW.created_at
BEGIN SELECT RAISE(ABORT, 'available_at precedes created_at'); END;

DROP TRIGGER withdrawals_immutable;
CREATE TRIGGER withdrawals_immutable BEFORE UPDATE OF
    seq, id, account, asset, chain, chips, fee, amount, address, created_at, available_at ON withdrawals
BEGIN SELECT RAISE(ABORT, 'withdrawal terms are immutable'); END;

-- Payout addresses an account has used or saved, with the first time it was
-- seen: an address is trusted once it is older than the new-address delay.
CREATE TABLE payout_addresses (
    account       TEXT NOT NULL REFERENCES accounts(id),
    address       TEXT NOT NULL,
    first_seen_at INTEGER NOT NULL,
    PRIMARY KEY (account, address)
) STRICT, WITHOUT ROWID;

-- Existing addresses count as seen since the account was created, so
-- long-time users are not delayed.
INSERT INTO payout_addresses (account, address, first_seen_at)
SELECT a.id, a.payout_address, a.created_at
  FROM accounts a
 WHERE a.payout_address IS NOT NULL
UNION
SELECT w.account, w.address, MIN(MIN(w.created_at), a.created_at)
  FROM withdrawals w JOIN accounts a ON a.id = w.account
 GROUP BY w.account, w.address
ON CONFLICT (account, address) DO UPDATE SET first_seen_at = MIN(first_seen_at, excluded.first_seen_at);

-- Deposit-to-withdrawal play-through, per account and withdrawable asset:
-- the chips credited by deposits and the chips the account has put into
-- real-money pots since (never above what the current deposits require).
-- Existing accounts start at zero: nothing is locked for old balances.
CREATE TABLE playthrough (
    account   TEXT NOT NULL REFERENCES accounts(id),
    asset     TEXT NOT NULL,
    deposited INTEGER NOT NULL CHECK (deposited >= 0),
    turnover  INTEGER NOT NULL CHECK (turnover >= 0 AND turnover <= deposited),
    PRIMARY KEY (account, asset)
) STRICT, WITHOUT ROWID;

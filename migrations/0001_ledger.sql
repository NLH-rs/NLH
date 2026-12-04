-- Accounts, per-asset balances, per-game escrow, the append-only journal and
-- the append-only house revenue ledger.
-- Balances and escrow are maintained ONLY by the journal trigger (and, for
-- chips leaving a game as house revenue, by the revenue trigger); every
-- balance-changing operation is a journal or revenue insert.

CREATE TABLE accounts (
    id             TEXT PRIMARY KEY NOT NULL,
    name           TEXT NOT NULL,
    token_hash     BLOB NOT NULL UNIQUE CHECK (length(token_hash) = 32),
    payout_address TEXT,
    auto_withdraw  INTEGER NOT NULL DEFAULT 0 CHECK (auto_withdraw IN (0, 1)),
    created_at     INTEGER NOT NULL,
    CHECK (auto_withdraw = 0 OR payout_address IS NOT NULL)
) STRICT;

CREATE TABLE balances (
    account TEXT NOT NULL REFERENCES accounts(id),
    asset   TEXT NOT NULL,
    chips   INTEGER NOT NULL CHECK (chips >= 0),
    PRIMARY KEY (account, asset)
) STRICT, WITHOUT ROWID;

CREATE TABLE escrow (
    game  TEXT PRIMARY KEY NOT NULL,
    asset TEXT NOT NULL,
    chips INTEGER NOT NULL CHECK (chips >= 0)
) STRICT;

CREATE TABLE journal (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    account    TEXT NOT NULL REFERENCES accounts(id),
    asset      TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN (
                   'deposit', 'play_grant', 'game_debit', 'game_credit',
                   'withdrawal_hold', 'withdrawal_refund')),
    delta      INTEGER NOT NULL,
    ref        TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK ((kind IN ('deposit', 'play_grant', 'game_credit', 'withdrawal_refund') AND delta > 0)
        OR (kind IN ('game_debit', 'withdrawal_hold') AND delta < 0))
) STRICT;

CREATE INDEX journal_account ON journal(account, id);
CREATE INDEX journal_ref ON journal(ref);
-- Externally triggered entries happen at most once per (kind, ref).
CREATE UNIQUE INDEX journal_once ON journal(kind, ref, asset, account)
    WHERE kind IN ('deposit', 'play_grant', 'withdrawal_hold', 'withdrawal_refund');

CREATE TRIGGER journal_no_update BEFORE UPDATE ON journal
BEGIN SELECT RAISE(ABORT, 'journal is append-only'); END;

CREATE TRIGGER journal_no_delete BEFORE DELETE ON journal
BEGIN SELECT RAISE(ABORT, 'journal is append-only'); END;

-- A game escrow holds exactly one asset.
CREATE TRIGGER journal_escrow_asset BEFORE INSERT ON journal
WHEN NEW.kind IN ('game_debit', 'game_credit')
 AND EXISTS (SELECT 1 FROM escrow WHERE game = NEW.ref AND asset <> NEW.asset)
BEGIN SELECT RAISE(ABORT, 'escrow asset mismatch'); END;

-- Note: CHECK constraints are evaluated on the proposed row of an INSERT even
-- when an ON CONFLICT clause turns it into an update, so rows are created at
-- zero first and then adjusted with an UPDATE (which is where CHECK (chips >= 0)
-- rejects overdrafts and over-credited escrows).
CREATE TRIGGER journal_apply AFTER INSERT ON journal
BEGIN
    INSERT INTO balances (account, asset, chips) VALUES (NEW.account, NEW.asset, 0)
        ON CONFLICT (account, asset) DO NOTHING;
    UPDATE balances SET chips = chips + NEW.delta
        WHERE account = NEW.account AND asset = NEW.asset;
    -- Game entries move the opposite amount into / out of the game's escrow.
    INSERT INTO escrow (game, asset, chips)
        SELECT NEW.ref, NEW.asset, 0 WHERE NEW.kind IN ('game_debit', 'game_credit')
        ON CONFLICT (game) DO NOTHING;
    UPDATE escrow SET chips = chips - NEW.delta
        WHERE game = NEW.ref AND NEW.kind IN ('game_debit', 'game_credit');
END;

-- House revenue, one append-only row per booking. Rake and tournament fees are
-- taken out of a game's escrow (ref = game id) in the same transaction that
-- persists the game; withdrawal fees (ref = withdrawal id) are booked by the
-- trigger in 0003 when the withdrawal is confirmed. Revenue is the only way
-- chips leave the books besides confirmed withdrawals.
CREATE TABLE revenue (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    asset      TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('rake', 'tournament_fee', 'withdrawal_fee')),
    chips      INTEGER NOT NULL CHECK (chips > 0),
    ref        TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX revenue_report ON revenue(asset, kind, created_at);
-- A tournament starts once and a withdrawal confirms once.
CREATE UNIQUE INDEX revenue_once ON revenue(kind, ref)
    WHERE kind IN ('tournament_fee', 'withdrawal_fee');

CREATE TRIGGER revenue_no_update BEFORE UPDATE ON revenue
BEGIN SELECT RAISE(ABORT, 'revenue is append-only'); END;

CREATE TRIGGER revenue_no_delete BEFORE DELETE ON revenue
BEGIN SELECT RAISE(ABORT, 'revenue is append-only'); END;

CREATE TRIGGER revenue_escrow_asset BEFORE INSERT ON revenue
WHEN NEW.kind IN ('rake', 'tournament_fee')
 AND NOT EXISTS (SELECT 1 FROM escrow WHERE game = NEW.ref AND asset = NEW.asset)
BEGIN SELECT RAISE(ABORT, 'game revenue needs an escrow of the same asset'); END;

-- CHECK (chips >= 0) on escrow rejects revenue larger than what the game holds.
CREATE TRIGGER revenue_apply AFTER INSERT ON revenue
WHEN NEW.kind IN ('rake', 'tournament_fee')
BEGIN
    UPDATE escrow SET chips = chips - NEW.chips WHERE game = NEW.ref;
END;

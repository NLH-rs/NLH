-- Accounts, the balance ledger (balances, escrow, journal, house revenue),
-- agent keys and private player notes.
-- Balances and escrow are maintained ONLY by the journal trigger (and, for
-- chips leaving a game as house revenue, by the revenue trigger); every
-- balance-changing operation is a journal or revenue insert.

-- Accounts: the player identity. Only the SHA-256 of the account token is stored.
-- `name_key` is the normalized name (see `store::name_key`: trimmed,
-- Unicode-lowercased, inner whitespace collapsed); names are unique
-- case-insensitively and the unique index is the source of truth, so two
-- sign-ups racing for one name cannot both succeed.
CREATE TABLE accounts (
    -- Never reuse a public invite number; UUIDs still identify players everywhere.
    invite_number  INTEGER PRIMARY KEY AUTOINCREMENT CHECK (invite_number > 0),
    invited_by     INTEGER REFERENCES accounts(invite_number) CHECK (invited_by < invite_number),
    id             TEXT NOT NULL UNIQUE,
    name           TEXT NOT NULL,
    token_hash     BLOB NOT NULL UNIQUE CHECK (length(token_hash) = 32),
    payout_address TEXT,
    auto_withdraw  INTEGER NOT NULL DEFAULT 0 CHECK (auto_withdraw IN (0, 1)),
    created_at     INTEGER NOT NULL,
    name_key       TEXT NOT NULL,
    CHECK (auto_withdraw = 0 OR payout_address IS NOT NULL)
) STRICT;

CREATE UNIQUE INDEX accounts_name_key ON accounts(name_key) WHERE name_key <> '';
-- Time series of the operator dashboard: sign-ups, active players, revenue.
CREATE INDEX accounts_created ON accounts(created_at);
CREATE INDEX accounts_invited_by ON accounts(invited_by) WHERE invited_by IS NOT NULL;

CREATE TRIGGER accounts_invite_kept BEFORE UPDATE ON accounts
WHEN NEW.invite_number <> OLD.invite_number OR NEW.invited_by IS NOT OLD.invited_by
BEGIN SELECT RAISE(ABORT, 'account invitation is immutable'); END;

CREATE TRIGGER accounts_name_key_required BEFORE INSERT ON accounts
WHEN NEW.name_key = ''
BEGIN SELECT RAISE(ABORT, 'accounts.name_key is required'); END;

CREATE TRIGGER accounts_name_key_kept BEFORE UPDATE OF name_key ON accounts
WHEN NEW.name_key = ''
BEGIN SELECT RAISE(ABORT, 'accounts.name_key is required'); END;

-- Per-asset balances: maintained ONLY by the journal trigger below.
CREATE TABLE balances (
    account TEXT NOT NULL REFERENCES accounts(id),
    asset   TEXT NOT NULL,
    chips   INTEGER NOT NULL CHECK (chips >= 0),
    PRIMARY KEY (account, asset)
) STRICT, WITHOUT ROWID;

-- Chips held by a game (table or tournament), per game id; maintained by the
-- journal and revenue triggers.
CREATE TABLE escrow (
    game  TEXT PRIMARY KEY NOT NULL,
    asset TEXT NOT NULL,
    chips INTEGER NOT NULL CHECK (chips >= 0)
) STRICT;

-- The append-only ledger of every balance change; `delta` is the signed chip amount.
CREATE TABLE journal (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    account    TEXT NOT NULL REFERENCES accounts(id),
    asset      TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN (
                   'deposit', 'play_grant', 'game_debit', 'game_credit',
                   'referral_inviter', 'referral_friend', 'withdrawal_hold', 'withdrawal_refund')),
    delta      INTEGER NOT NULL,
    ref        TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK ((kind IN ('deposit', 'play_grant', 'game_credit', 'referral_inviter',
                     'referral_friend', 'withdrawal_refund') AND delta > 0)
        OR (kind IN ('game_debit', 'withdrawal_hold') AND delta < 0))
) STRICT;

CREATE INDEX journal_account ON journal(account, id);
CREATE INDEX journal_ref ON journal(ref);
-- Players who sat down (bought in) in a period.
CREATE INDEX journal_buy_ins ON journal(created_at, account) WHERE kind = 'game_debit';
-- Externally triggered entries happen at most once per (kind, ref).
CREATE UNIQUE INDEX journal_once ON journal(kind, ref, asset, account)
    WHERE kind IN ('deposit', 'play_grant', 'withdrawal_hold', 'withdrawal_refund');

CREATE TRIGGER journal_no_update BEFORE UPDATE ON journal
BEGIN SELECT RAISE(ABORT, 'journal is append-only'); END;

CREATE TRIGGER journal_no_delete BEFORE DELETE ON journal
BEGIN SELECT RAISE(ABORT, 'journal is append-only'); END;

-- A game escrow holds exactly one asset.
CREATE TRIGGER journal_escrow_asset BEFORE INSERT ON journal
WHEN NEW.kind IN ('game_debit', 'game_credit', 'referral_inviter', 'referral_friend')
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
        SELECT NEW.ref, NEW.asset, 0 WHERE NEW.kind IN ('game_debit', 'game_credit', 'referral_inviter', 'referral_friend')
        ON CONFLICT (game) DO NOTHING;
    UPDATE escrow SET chips = chips - NEW.delta
        WHERE game = NEW.ref AND NEW.kind IN ('game_debit', 'game_credit', 'referral_inviter', 'referral_friend');
END;

-- House revenue, one append-only row per booking. Rake and tournament fees are
-- taken out of a game's escrow (ref = game id) in the same transaction that
-- persists the game; withdrawal fees (ref = withdrawal id) are booked by the
-- trigger in 0002_payments when the withdrawal is confirmed. Revenue is the only way
-- chips leave the books besides confirmed withdrawals.
CREATE TABLE revenue (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    asset      TEXT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('rake', 'tournament_fee', 'withdrawal_fee')),
    -- Keep the once-only tournament start even if referrals consume the full fee.
    chips      INTEGER NOT NULL CHECK (chips > 0 OR (chips = 0 AND kind = 'tournament_fee')),
    ref        TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX revenue_report ON revenue(asset, kind, created_at);
CREATE INDEX revenue_time ON revenue(created_at);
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
    last_used_at INTEGER,
    -- The default key: the owner can always see it again without the server
    -- storing it. Its secret is derived from the account token and the key id
    -- (see `store::agent_keys`), so a token rotation re-derives the hash.
    is_default   INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    -- An app connected with OAuth (see `api::oauth`): its client (a registered
    -- id or its metadata document URL) and name. Approving a client creates
    -- this row with a random secret that is never shown, so the app lists in
    -- the owner's Profile, counts toward `accounts.max_agent_keys` and is
    -- disconnected like any key is revoked. NULL for ordinary keys.
    oauth_client      TEXT,
    oauth_client_name TEXT
) STRICT, WITHOUT ROWID;

CREATE INDEX agent_keys_account ON agent_keys(account, created_at, id);

-- At most one default key per account. Revoking it makes the owner's next
-- request provision a fresh one (new id, hence a new secret).
CREATE UNIQUE INDEX agent_keys_default ON agent_keys(account) WHERE is_default = 1;

-- One grant per account and app: approving again replaces it.
CREATE UNIQUE INDEX agent_keys_oauth ON agent_keys(account, oauth_client) WHERE oauth_client IS NOT NULL;

-- Apps registered with `POST /register` (RFC 7591). Apps identified by a
-- metadata document URL (CIMD) are fetched and cached in memory, not stored.
CREATE TABLE oauth_clients (
    id            TEXT PRIMARY KEY NOT NULL,
    name          TEXT NOT NULL,
    -- JSON array of redirect URIs, validated when registered.
    redirect_uris TEXT NOT NULL,
    client_uri    TEXT,
    logo_uri      TEXT,
    created_at    INTEGER NOT NULL,
    -- Set when an owner approves the client; never-used clients are evicted
    -- first when `oauth.max_clients` is reached.
    last_used_at  INTEGER
) STRICT, WITHOUT ROWID;

CREATE INDEX oauth_clients_age ON oauth_clients(last_used_at, created_at);

-- OAuth access and refresh tokens of a grant, by SHA-256 like every other
-- secret; they go with the grant's agent key.
CREATE TABLE oauth_tokens (
    token_hash BLOB PRIMARY KEY NOT NULL CHECK (length(token_hash) = 32),
    kind       TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
    key_id     TEXT NOT NULL REFERENCES agent_keys(id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    -- A refresh token is single use: once rotated it stays on record until it
    -- expires, so presenting it again (a stolen copy) revokes the whole grant.
    used       INTEGER NOT NULL DEFAULT 0 CHECK (used IN (0, 1))
) STRICT, WITHOUT ROWID;

CREATE INDEX oauth_tokens_key ON oauth_tokens(key_id);
CREATE INDEX oauth_tokens_expiry ON oauth_tokens(expires_at);

-- What `account` privately remembers about `player`. A note has text, a colour
-- label, or both; clearing both deletes the row.
CREATE TABLE player_notes (
    account    TEXT NOT NULL REFERENCES accounts(id),
    player     TEXT NOT NULL REFERENCES accounts(id),
    text       TEXT NOT NULL,
    label      TEXT CHECK (label IS NULL OR label IN ('red', 'orange', 'yellow', 'green', 'blue', 'purple')),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (account, player),
    CHECK (account <> player),
    CHECK (text <> '' OR label IS NOT NULL)
) STRICT, WITHOUT ROWID;

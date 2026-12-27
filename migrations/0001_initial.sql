-- Initial schema for a fresh NLH database.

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
-- withdrawals_fee_revenue trigger when the withdrawal is confirmed. Revenue is
-- the only way chips leave the books besides confirmed withdrawals.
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
    -- Public benchmark identity, kept when the label is hidden; NULL until the
    -- owner opts in. The label is shown in rankings; `benchmark_name_key` is
    -- its case-folded form for lookups.
    benchmark_id       TEXT,
    benchmark_label    TEXT,
    benchmark_name_key TEXT,
    -- Explicit consent to link the published label to the owning account.
    benchmark_profile  INTEGER NOT NULL DEFAULT 0
        CHECK (benchmark_profile IN (0, 1) AND (benchmark_profile = 0 OR benchmark_label IS NOT NULL)),
    CHECK ((benchmark_label IS NULL) = (benchmark_name_key IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX agent_keys_account ON agent_keys(account, created_at, id);
CREATE UNIQUE INDEX agent_keys_benchmark_id ON agent_keys(benchmark_id)
    WHERE benchmark_id IS NOT NULL;
CREATE INDEX agent_keys_benchmark_name ON agent_keys(benchmark_name_key)
    WHERE benchmark_name_key IS NOT NULL;

-- At most one default key per account. Revoking it makes the owner's next
-- request provision a fresh one (new id, hence a new secret).
CREATE UNIQUE INDEX agent_keys_default ON agent_keys(account) WHERE is_default = 1;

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

-- An app connected with OAuth (see `api::oauth`) plays as the agent key its
-- owner picked. One key can have several apps, or one app on several computers;
-- ending a connection leaves the key and the other connections alone.
CREATE TABLE oauth_connections (
    id          TEXT PRIMARY KEY NOT NULL,
    key_id      TEXT NOT NULL REFERENCES agent_keys(id) ON DELETE CASCADE,
    -- A registered id or the URL of the client's metadata document.
    client_id   TEXT NOT NULL,
    client_name TEXT NOT NULL,
    created_at  INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX oauth_connections_key ON oauth_connections(key_id, created_at, id);

-- OAuth access and refresh tokens of a connection, by SHA-256 like every other
-- secret; they go with the connection.
CREATE TABLE oauth_tokens (
    token_hash    BLOB PRIMARY KEY NOT NULL CHECK (length(token_hash) = 32),
    kind          TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
    connection_id TEXT NOT NULL REFERENCES oauth_connections(id) ON DELETE CASCADE,
    expires_at    INTEGER NOT NULL,
    created_at    INTEGER NOT NULL,
    -- A refresh token is single use: once rotated it stays on record until it
    -- expires, so presenting it again (a stolen copy) ends the connection.
    used          INTEGER NOT NULL DEFAULT 0 CHECK (used IN (0, 1))
) STRICT, WITHOUT ROWID;

CREATE INDEX oauth_tokens_connection ON oauth_tokens(connection_id);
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

-- Payments: deposits and withdrawals.

-- Payroof deposit addresses and the idempotent deposit receipts. An account has one
-- reference; its addresses, one per chain, are those with the reference's address_index.
-- Payroof stops watching addresses that were never paid at watch_until (NULL: never), and
-- the reference then gets a new index. Former addresses stay, so late events still match.

CREATE TABLE deposit_references (
    account       TEXT PRIMARY KEY NOT NULL REFERENCES accounts(id),
    reference     TEXT NOT NULL UNIQUE,
    address_index INTEGER NOT NULL CHECK (address_index >= 0),
    watch_until   INTEGER,             -- Unix ms
    refreshed_at  INTEGER NOT NULL     -- when Payroof last confirmed the addresses, Unix ms
) STRICT;

CREATE TABLE deposit_addresses (
    account       TEXT NOT NULL REFERENCES deposit_references(account),
    address_index INTEGER NOT NULL,
    chain         INTEGER NOT NULL,    -- EIP-155 chain id
    address       TEXT NOT NULL,       -- lowercase 0x
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (account, address_index, chain),
    UNIQUE (address, chain)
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
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    id           TEXT NOT NULL UNIQUE,
    account      TEXT NOT NULL REFERENCES accounts(id),
    asset        TEXT NOT NULL,
    chain        INTEGER NOT NULL CHECK (chain > 0),   -- EIP-155 id the payout is sent on
    chips        INTEGER NOT NULL CHECK (chips > 0),
    fee          INTEGER NOT NULL CHECK (fee >= 0),
    amount       TEXT NOT NULL,   -- base units sent, decimal
    address      TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending' CHECK (status IN (
                     'pending', 'signed', 'broadcast', 'confirmed', 'failed', 'cancelled')),
    nonce        INTEGER CHECK (nonce IS NULL OR nonce >= 0),
    raw_tx       TEXT,
    tx_hash      TEXT UNIQUE,
    error        TEXT,
    block        INTEGER,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    -- Unix ms: the payout worker takes a pending withdrawal only from then on.
    available_at INTEGER NOT NULL DEFAULT 0,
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

CREATE TRIGGER withdrawals_available_at BEFORE INSERT ON withdrawals
WHEN NEW.available_at < NEW.created_at
BEGIN SELECT RAISE(ABORT, 'available_at precedes created_at'); END;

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

-- Deposit-to-withdrawal play-through, per account and withdrawable asset:
-- the chips credited by deposits and the chips the account has put into
-- real-money pots since (never above what the current deposits require).
CREATE TABLE playthrough (
    account   TEXT NOT NULL REFERENCES accounts(id),
    asset     TEXT NOT NULL,
    deposited INTEGER NOT NULL CHECK (deposited >= 0),
    turnover  INTEGER NOT NULL CHECK (turnover >= 0 AND turnover <= deposited),
    PRIMARY KEY (account, asset)
) STRICT, WITHOUT ROWID;

-- Game state and history: persisted tables and tournaments, finished hands.

-- Authoritative persisted game state (tables and tournaments), one JSON document each.
CREATE TABLE game_snapshots (
    id         TEXT PRIMARY KEY NOT NULL,
    kind       TEXT NOT NULL,
    json       TEXT NOT NULL,
    revision   INTEGER NOT NULL CHECK (revision >= 0),
    updated_at INTEGER NOT NULL
) STRICT;

CREATE INDEX game_snapshots_kind ON game_snapshots(kind);

-- Finished hands, written in the transaction that commits the game they were
-- played in. `detail` is the JSON document of `history::StoredHand` (including
-- hole cards: what a viewer sees is decided when the hand is read).
-- A hand is either a cash hand (`game` = the table id) or a tournament hand
-- (`tournament` and `table_number`).
CREATE TABLE hands (
    id           TEXT PRIMARY KEY NOT NULL,
    game         TEXT,
    tournament   TEXT,
    table_number INTEGER,
    hand_number  INTEGER NOT NULL,
    asset        TEXT NOT NULL,
    started_at   INTEGER NOT NULL,
    ended_at     INTEGER NOT NULL,
    detail       TEXT NOT NULL,
    CHECK ((game IS NULL) <> (tournament IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX hands_recent ON hands(ended_at DESC, id DESC);
CREATE INDEX hands_game ON hands(game, ended_at DESC, id DESC) WHERE game IS NOT NULL;
CREATE INDEX hands_tournament ON hands(tournament, ended_at DESC, id DESC) WHERE tournament IS NOT NULL;

-- Who was dealt into which hand, for per-player history and benchmarks.
-- `ended_at` repeats the hand's so a player's list is one index range scan.
CREATE TABLE hand_players (
    hand       TEXT NOT NULL REFERENCES hands(id),
    player     TEXT NOT NULL,
    ended_at   INTEGER NOT NULL,
    asset      TEXT NOT NULL,
    tournament INTEGER NOT NULL CHECK (tournament IN (0, 1)),
    agent_only INTEGER NOT NULL CHECK (agent_only IN (0, 1)),
    net_bb     REAL NOT NULL,
    -- The agent key that made all of this player's accepted decisions in the
    -- hand. No foreign key: revocation hides the benchmark without rewriting
    -- history.
    agent_key  TEXT,
    PRIMARY KEY (player, ended_at, hand)
) STRICT, WITHOUT ROWID;

CREATE INDEX hand_players_hand ON hand_players(hand);
CREATE INDEX hand_players_time ON hand_players(ended_at);
CREATE INDEX hand_players_agent_time ON hand_players(ended_at) WHERE agent_only = 1;
CREATE INDEX hand_players_key_time ON hand_players(agent_key, ended_at)
    WHERE agent_key IS NOT NULL;

-- Scoped hand pages read one owner's attributed hands in cursor order.
CREATE INDEX hand_players_owner_key_time ON hand_players(player, agent_key, ended_at, hand, asset)
    WHERE agent_key IS NOT NULL;

-- Public lifetime and per-context stats, updated in the hand's commit.
CREATE TABLE player_stats (
    player   TEXT NOT NULL,
    context  TEXT NOT NULL,
    counters TEXT NOT NULL,
    PRIMARY KEY (player, context)
) STRICT, WITHOUT ROWID;

-- Same lifetime and context counters as player_stats, partitioned by exact
-- owner and internal key. Publication and consent are checked on public reads.
-- Like hand_players.agent_key, this is historical and has no key foreign key.
CREATE TABLE benchmark_key_stats (
    player    TEXT NOT NULL,
    agent_key TEXT NOT NULL,
    context   TEXT NOT NULL,
    counters  TEXT NOT NULL,
    PRIMARY KEY (player, agent_key, context)
) STRICT, WITHOUT ROWID;

-- When a tournament finished: its hands' cards become public a while later.
CREATE TABLE tournament_results (
    tournament  TEXT PRIMARY KEY NOT NULL,
    finished_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

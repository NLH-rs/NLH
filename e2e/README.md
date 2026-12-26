# nlh end-to-end harness

A Docker Compose stack (project `nlh-e2e`) plus a Rust harness (`nlh-e2e`, standalone crate, not a
member of the root workspace) that drives it.

```
anvil (chain 31337, 1s blocks)  <-- payroof (watches deposits, signs webhooks)  --> nlh (poker server)
        ^                                                                              |
        +------------------------ nlh hot wallet pays withdrawals ---------------------+
```

## Run

```sh
e2e/run.sh                                   # everything, default simulation
e2e/run.sh --players 20 --duration-secs 90 --seed 42 --tournaments 2
E2E_KEEP=1 e2e/run.sh ...                    # leave the stack running afterwards
E2E_UNTIL=bootstrap e2e/run.sh               # stop after the Payroof bootstrap (no nlh build)

# Reuse a local development build instead of compiling a second, release harness.
cargo build --locked --manifest-path e2e/Cargo.toml
E2E_BIN="$PWD/e2e/target/debug/nlh-e2e" e2e/run.sh --players 20 --duration-secs 90
```

Arguments are passed to `nlh-e2e simulate` (`--help` lists them: `--seed`, `--players`,
`--duration-secs`, `--drain-secs`, `--tournaments`, `--no-fuzz`, `--ws-fraction`, ...). The simulator prints its seed
first; reuse it with `--seed` (task scheduling and server randomness are not reproducible, only the
players' choices are).

The simulator solves nlh's own Altcha proof of work (`GET /v1/altcha`) before every sign-up, table and
tournament creation, so `nlh.e2e.toml` keeps `[altcha]` at its defaults.

Prerequisites: `docker` with the compose plugin, a Rust toolchain (`cargo`), `openssl`, and the
Payroof image `payroof:local` (`docker build -t payroof:local <payroof checkout>`; override the
name with `PAYROOF_IMAGE`). The Foundry image `ghcr.io/foundry-rs/foundry:latest` is pulled if
missing. Works on macOS and Linux (GitHub `ubuntu-latest`); every cargo artefact goes to `e2e/target`.

Output: `e2e/target/report.json` (counters, HTTP status histogram, seat-assignment histogram,
tournament and deposit logs, failures), `e2e/target/logs/` (build logs, `simulate.log`, and on
failure every container log). Exit status is non-zero on any failure. The stack is always removed
on exit (`docker compose down -v`) unless `E2E_KEEP=1` and the run passed.

## Phases (run.sh)

1. build the harness and the nlh image (`build: ..`, root Dockerfile), reset any old stack;
2. `anvil` up, `deploy-token` (TestToken "TUSD", 6 decimals), fund the payers and the hot wallet, and
   `deploy-factory` (Payroof's deposit factory);
3. render `target/run/payroof.toml` from `payroof.e2e.toml`, start `payroof`;
4. `bootstrap-payroof`: ALTCHA, recovery key and a `create2` project with a merchant from a random
   mnemonic (`PROJECT_MODE=bip32`: the extended public key of `m/44'/60'/0'/1` instead), webhook `http://nlh:8080/v1/payroof/webhook`; writes `target/run/bootstrap.env`;
5. render `target/run/nlh.toml` from `nlh.e2e.toml`, secrets go in env, start `nlh`;
6. `simulate`.

Generated files (keys, tokens, mnemonic) live in `e2e/target/run/` (git-ignored, regenerated every run).

## Subcommands

* `nlh-e2e anvil-key --index N` - Anvil dev account N (mnemonic `test ... junk`). Account 0 deploys,
  1..16 fund players, 49 is the nlh hot wallet (`NLH_PAYOUT_PRIVATE_KEY`).
* `nlh-e2e deploy-token` - compiles `contracts/TestToken.sol` with `solc` (`--solc`, `$SOLC` or `solc` on
  PATH); if no `solc` is available it deploys the committed `contracts/TestToken.bin`, so CI needs no
  compiler. Regenerate the .bin with `solc --bin --optimize --no-cbor-metadata contracts/TestToken.sol`.
* `nlh-e2e bootstrap-payroof` - see phase 4.
* `nlh-e2e simulate` - see below.

## What `simulate` does

All server calls live in `src/sim/api.rs` (paths and payloads) and `src/sim/view.rs` (parsers of
the table/tournament views, which nest under `table` / `tournament`, and the legal-action chooser);
adapt those two files when the API moves. Fuzz expectations in `src/sim/fuzz.rs` are strict
`(status, error code)` pairs taken from the server's documented codes. Players are concurrent tokio tasks; each loops over weighted behaviours:

* top-ups: random ETH / TUSD amounts (with dust and sub-unit amounts) sent from unlocked Anvil
  accounts to the player's deposit address; asserts the receipt `chips == floor(amount/unit)` and
  `dust == amount % unit`;
* cash tables: quick-seat and explicit joins, random legal actions from the view, rebuys, leaving
  mid-hand or between hands, "connection drops" (stops acting; server timeouts must check/fold and
  remove the seat), auto-withdraw after cash-out;
* tournaments: lobby templates and director-created ones (> 9 entrants = multi-table), rushes,
  random unregisters, owner start/cancel, prizes must sum to the pool;
* withdrawals: valid, invalid (limits, balance, addresses, types) and cancelled ones;
* fuzzing: malformed/typed/unknown-field JSON, bad auth, bad UUIDs, stale revisions, out-of-turn
  actions, huge numbers, oversized bodies, wrong methods, concurrent double requests, forged webhooks;
* WebSocket bots (below) and WebSocket fuzzing (below).

### WebSocket bots (`--ws-fraction`, default 0.4)

That share of the players follows the server over `GET /v1/ws` instead of polling REST. A bot keeps
one connection for the whole run, authenticated at random with the `Authorization` header or a
single-use ticket (`POST /v1/ws/ticket`), and subscribes to `account` (some also to `lobby`), to the
`table:<id>` topic while seated at a cash table and to `tournament:<id>` plus
`tournament:<id>:table:<n>` in tournaments. It acts on pushed `update` frames (actions still go over
HTTP). Some sessions also open an anonymous second connection on the same topics. Checks:

* connections drop at random (clean close or abrupt TCP drop); the bot reconnects, re-subscribes and
  continues from the new `snapshot`; the server restart (`1001`) is handled the same way. Any server
  close other than `1001` or a vanished peer (`4000` ping timeout, `4001` slow client, `1011`, ...) fails;
* no frame ever carries another player's hole cards (authenticated viewers see at most their own pair,
  anonymous ones none before showdown); revisions never go back on a connection, an `update` never
  repeats the previous state, only documented frame types and error codes appear;
* when a table topic goes quiet, REST is fetched: if REST is ahead the push must follow within 3 s
  (`ws_missed_update`), and at equal revision both JSON documents must be identical;
* account topic: every credited deposit shows up in the pushed receipts, every new withdrawal is
  pushed, pushed withdrawal statuses only move forward, and at the end the pushed state (and a fresh
  snapshot) equals `/v1/me`, `/v1/deposits` and `/v1/withdrawals`.

`--ws-max-subscriptions` and `--ws-max-message-bytes` must match `[websocket]` in `nlh.e2e.toml`
(6 and 4096; the ticket TTL is 5 s so the expiry case is quick).

### WebSocket fuzzing (part of the fuzz behaviours, skipped by `--no-fuzz`)

Invalid JSON and wrong shapes, unknown ops and topics (`bad_request`, `invalid_topic`, `not_found`,
`not_subscribed`, each followed by a ping to prove the connection survived), a frame of exactly
`max_message_bytes` (served) and one byte more (close `1009`), binary frames (close `1003`),
`account` without credentials (`unauthorized`), garbage / reused / expired tickets and bad bearer
tokens (HTTP 401), subscribing past `max_subscriptions` (`too_many_subscriptions`), non-upgrade
requests, ping bursts and clients that vanish mid-handshake. Nothing may produce a 5xx or crash the
server.

### Rake, fees and revenue

The e2e config enables the cash-table rake (`[rake]` 5 %, cap 3 big blinds, no flop no drop; presets
`ETH 1/2` 3 % / 2 bb, `TUSD 5/10` 5 % / 3 bb, `PLAY 10/20` no rake), tournament fees (templates
`PLAY Turbo 18` 100+10, `PLAY SNG 4` 50+5, `ETH SNG 3` 400+40; API-created ones 5 %) and withdrawal
fees (ETH 10 chips). Checks:

* every finished hand a player (REST or push) sees: `rake == min(floor(pot*bps/10000), cap)` (0 before
  the flop), `payouts + rake == pot`, per-pot rakes add up, tables carry the policy of their preset;
  tournament hands are never raked;
* per asset at the end (everything settled, escrow empty): the clients' own sums give
  `credited == balances + escrow + held + confirmed + revenue`, the rake revenue equals the chips
  that left the system at tables (credited minus balances, withdrawals, tournament fees and withdrawal
  fees), observed rake <= revenue.rake (hands the bots did not watch are not counted),
  `tournament_fee == sum(fee * entrants)` over every tournament seen running or finished (refunds on
  unregister/cancel net out), `withdrawal_fee == fee * confirmed withdrawals`;
* revenue only grows, its `u128` sums are decimal strings and add up; `GET /v1/admin/revenue` equals
  the treasury (also `?asset=`, `?since=` in the future, unknown asset); `GET /v1/admin/deposits`
  lists the credited receipts and nothing credited among the rejected ones.

Restart scenario: `e2e/run.sh --restart-at-secs 100 ...` restarts the nlh container gracefully
(SIGTERM, via `target/run/restart-nlh.sh`, exported as `NLH_RESTART_CMD`) in the middle of the run
while players keep playing (refused connections are waited out). The simulator snapshots the lobby,
tournaments and treasury totals right before, and afterwards asserts that every occupied table and
every tournament survived, hand numbers and phases never go back, treasury totals never shrink and
the invariant holds. `run.sh` finally fails the run if the nlh log has `ERROR` or panic lines.

Invariants: no 5xx ever; `/v1/admin/treasury` invariant flags true every 3 s and at the end; per
asset the ledger identity including revenue (see above); play money conserved (balances + revenue =
starting balances); every confirmed withdrawal has a successful receipt and the recipient's on-chain balance grew by
exactly `chips * unit`; auto-withdraw players got a queued withdrawal; the seat histogram shows more
than one table.

## Payroof notes

* `contracts/PayroofFactory.hex` is a copy of `contracts/factory.creation.hex` of the Payroof release in
  `.github/workflows/ci.yml`. Update both together: Payroof offers `create2` only with its exact factory.
* ALTCHA: `GET /v1/altcha?purpose=project`, solved with the `altcha` crate pinned to Payroof's
  version (`=1.1.0`); challenges are single-use and expire in 120 s.
* Rate limits (`project_per_minute` = 3 etc.) are raised in `payroof.e2e.toml`.
* Payroof resolves the webhook hostname when the webhook is created, but nlh needs the webhook
  secret to start. `webhook-placeholder` owns the DNS alias `nlh` during the bootstrap and is
  removed right before the real nlh starts.
* The image ships `/data` owned by its non-root user (65532), so a fresh named volume inherits that ownership.

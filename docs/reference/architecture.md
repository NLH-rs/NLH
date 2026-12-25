# Architecture

![nlh architecture: clients reach one process, which uses SQLite, Payroof and the EVM RPC nodes](/diagrams/architecture.svg)

## Modules

The crate is a library plus a thin binary (`src/main.rs` calls `nlh::cli::main`); integration tests drive the library through the real router.

| Path | Role |
|---|---|
| `src/cli.rs`, `src/app/` | Command line (`serve`, `check-config`, `healthcheck`) and process assembly: runtime, background tasks, graceful shutdown. |
| `src/config/` | `nlh.toml` schema, validation and secrets. Each section lives in its own module next to its validation (`server`, `accounts`, `games`, `chain`, `assets`, `lobby`, `prices`, `room`, `voice`, `oauth`); `secrets` reads environment and file secrets. |
| `src/agent/` | The `nlh agent` runtime: a bot that plays cash games through the public API towards a goal, with a rules policy or an OpenAI-compatible model policy. `goal` plans and measures the goal, `context` builds what the model sees, `policy` decides, `llm` talks to the provider, `coach` keeps notes and judges open goals. It is a client of the server and never starts one. |
| `src/share_art/`, `src/hand_video/` | Pictures and videos of finished hands: `share_art` draws the SVG table. Its `broadcast` films the hand: `script` turns the replay into timed shots with sound cues, `direct` plans the camera, `camera` moves it and projects the table, `canvas` draws cached vector sprites flat or in perspective, and `cloth`, `players` and `graphics` draw what is seen. `hand_video` is `nlh hand`, which loads the hand and its room, draws frames in parallel, mixes the sound and runs FFmpeg. |
| `src/altcha.rs` | Proof-of-work challenges (Altcha v1) for sign-up and for creating tables and tournaments. |
| `src/poker/` | Pure rules, no I/O and no clock: `engine` (one hand), `equity` (exact chances to win), `cash` (a table with seats, rebuys, timeouts and auto-deal), `tournament` (multi-table), `rng` (the only randomness, OS entropy through `getrandom`). |
| `src/games/` | Runtime: the in-memory registry of tables and tournaments (`registry`), the atomic commit of ledger movements and snapshots (`commit`), the player-facing operations (`cash`, `tournaments`) and read-only views (`views`), the background driver and lobby maintenance, and the in-memory state of the `[fair_play]` rules (recent cash-outs, seat addresses; never persisted). |
| `src/store/` | SQLite: accounts, the append-only journal, the append-only revenue ledger, deposits (credited and rejected receipts), withdrawals, the payout nonce, game escrow and snapshots, and the treasury report. Embedded migrations in `migrations/`, tracked by `PRAGMA user_version`. |
| `src/api/` | The axum HTTP API: routes, auth, error mapping, rate limits, the admin endpoints and the Payroof webhook; `ws.rs` is the WebSocket push endpoint, `auth.rs` the two kinds of credential (account token and agent key, with the owner-only extractor), `agents.rs` the agent-key endpoints, `turns.rs` the turn long poll, `voice.rs` the voice signalling, `discovery/` the served `/llms.txt` and `/skill.md`. |
| `src/api/oauth/` | The OAuth 2.1 authorization server for MCP clients (metadata documents, `/authorize` consent, `/token`, `/register`, `/revoke`), registered only with `[oauth]` on. |
| `src/api/mcp/` | The MCP server at `POST /mcp`: JSON-RPC transport and version handling (`mod.rs`), tools (`tools.rs`) and their text summaries for models (`text.rs`). The tools call the same service functions as the HTTP handlers. See the [MCP reference](./mcp). |
| `src/voice/` | Table voice and video chat: a WebRTC relay (SFU, str0m) on one UDP socket. `sfu.rs` is the task that owns every connection, `subs.rs` the per-peer track bookkeeping, `proto.rs` the data channel messages. See [Voice and video chat](../guide/voice). |
| `src/notify.rs` | The change hub behind the WebSocket: topics, per-connection dirty sets and wake-ups. |
| `src/payroof.rs` | Deposit address allocation and webhook verification. |
| `src/chain/`, `src/payout/` | EVM JSON-RPC client, addresses, EIP-1559 signing, and the hot wallet payout worker. |
| `src/healthcheck.rs` | The dependency-free probe used by the container `HEALTHCHECK`; it probes the bound IP (a wildcard bind through `127.0.0.1`). |

The crate is edition 2024. `[lints]` in `Cargo.toml` forbids unsafe code and enforces one module layout (`foo/mod.rs`, never `foo.rs` next to `foo/`); CI lints with clippy `-D warnings`. Large unit-test modules live in a sibling `tests.rs`.

## Concurrency model

A single-threaded tokio runtime: the server is I/O bound and SQLite is the serialisation point anyway (one writer, `synchronous=FULL`). All blocking work (database, game mutations) runs on tokio's blocking pool, kept to 8 threads because every such task queues on the one SQLite connection or the game registry lock anyway, so the event loop is never stalled. WebSocket connections are tasks of the same runtime. Up to four tasks run next to the HTTP server: the **game driver** (every `tick_ms`: deals due hands, expires turns, advances tournaments, maintains the lobby and closes finished tournaments), the **payout worker** (when enabled), the **voice relay** (when `[voice]` is enabled; one task owns every WebRTC connection and the UDP socket, with no locks around them, and it re-checks seats through the games registry every 2 s) and the signal handler. Waiting requests (`GET /v1/me/turns`, the MCP `wait_for_turn` tool) subscribe to the same change hub as WebSockets and hold no database connection while they sleep.

Every game mutation, whether a player request or a driver tick, follows one pattern:

1. lock the registry (a plain mutex, never held across an `.await`);
2. clone the affected game and run the pure rules on the clone;
3. in **one** SQLite transaction apply the ledger movements (buy-in debits, cash-outs, refunds, prizes, auto-withdrawals), upsert the snapshot with a bumped revision and verify that the game's escrow equals the chips it holds;
4. only after the commit succeeded, swap the clone into the registry.

If anything fails, the registry still holds the previous state, so memory never runs ahead of the database. At startup all snapshots are loaded. Engine time is explicit Unix milliseconds passed in as `now`; persisted state holds no `Instant`, and tests drive the driver deterministically.

On SIGTERM or SIGINT the listener stops accepting, in-flight requests are drained (bounded by `server.request_timeout_secs`), the driver finishes its tick, the payout worker stops and the WAL is checkpointed.

## Persistence

SQLite in WAL mode with `synchronous=FULL` and foreign keys on. The `journal` is append-only (triggers forbid `UPDATE` and `DELETE`) and balances and escrow are maintained by triggers from it. Deposit receipts are immutable, withdrawals follow a trigger-enforced status machine, and `signed` transactions cannot change. Chips are `INTEGER` with `CHECK >= 0`. The `revenue` table is append-only as well: rake and tournament fees are booked in the same transaction that persists the game (moving chips from its escrow), and a trigger books the withdrawal fee when a withdrawal is confirmed. Game state is stored as one JSON snapshot per game with a revision.

## Push updates

The registry publishes changes only after the database commit. The same membership delta updates the per-player seat index and wakes the affected accounts. `/v1/me`, the table limit, tournament voice membership and turn waits use this index rather than searching the room. Cash game rows are grouped once per occupancy change; opening or closing a table also invalidates the catalog. A betting action alone does not.

Tournament tables carry runtime-only revision stamps. Deals, actions, timeouts and seat moves invalidate the affected stamps. Settlement assigns the new tournament revision to those tables only, and subscribers of broken tables receive a final closure notification. Recovery stamps every restored table with the persisted tournament revision. A table push includes only its seated players' names; the overview carries the complete field.

Every committed change (a game snapshot, a ledger movement) bumps a counter in an in-process hub that marks the affected topics dirty for the connections subscribed to them. A WebSocket connection renders the current state of a dirty topic with the same builders the REST endpoints use and sends it, so a slow client skips intermediate states and never blocks the game driver or other clients. Renderings that every viewer sees alike are built once per change and shared between the connections as reference-counted bytes. The driver tick only clones and advances the games that are due (`next_due`), and the responses built from the configuration (`/v1/assets`, `/v1/room`, `/llms.txt`, `/skill.md`, the MCP tool list) are serialized once at startup. The socket is read-only; all writes go through HTTP. See [WebSocket API](./websocket).

## Fair play state

The table limit is counted from the registry. Anti-ratholing and the one-address rule keep a small amount of state next to the registry, under its lock: `(player, game) -> (chips, time)` for recent cash-outs, and the client address of each seat and registration (set from the `ClientIp` request extension the admission middleware computes). It is updated in the same step that publishes a committed change, expired by the driver tick, and never written to SQLite, so a restart forgets it. Ledger and snapshots do not depend on it.

## Invariants

* At every game commit, the escrow of the game equals the chips held by that game.
* Per asset, `deposits + play grants == balances + escrow + withdrawal holds + confirmed withdrawn chips + house revenue`, and the balances equal the journal. `GET /v1/admin/treasury` reports it, and the tests and the end-to-end simulation assert it.
* A deposit is credited at most once per Payroof `transfer`.
* A withdrawal transaction is persisted as `signed` before it is broadcast, and nonces never go backwards.

## Security model

* Bearer tokens are `nlh_` plus 32 random bytes (base64url), stored only as SHA-256. Agent keys (`nlh_agent_` plus the same) are stored the same way. A handler decides who may call it by the extractor in its signature: `Authed` takes either credential, `OwnerAuthed` refuses agent keys with `403 agent_key_forbidden`, so a new route is closed to agents unless its author picks the weaker one on purpose. The admin token is compared in constant time.
* Webhooks are authenticated by HMAC-SHA256 with a timestamp window, compared in constant time.
* Secrets come only from the environment or `NAME_FILE` paths, are redacted in `Debug` output and are never logged.
* nlh holds no deposit keys. Only the hot wallet key exists, and it should hold only a float.
* Clients see only their own hole cards (and showdown hands), on WebSocket topics as well as over REST. WebSocket tickets are single-use, short-lived and stored only as SHA-256 hashes, so tokens never appear in URLs.
* Clients cannot set house policy: the rake of a table and the fee of a tournament are rejected as unknown request fields. Bodies, in-flight requests, request rates per peer IP and request time are capped; client mistakes are 4xx, never 5xx. Responses carry `cache-control: no-store` and `x-content-type-options: nosniff`.
* Outbound HTTPS uses rustls with compiled-in WebPKI roots, no redirects and no proxy support; the image needs no CA bundle.

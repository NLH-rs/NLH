# HTTP API

### Invitations and lobby selection

`GET /v1/room` includes `money_mode` (`play`, `real` or `both`, derived from the
configured assets), `play_money_default` (a preference when both are available),
`web_url` and `invitations` (`friend_bps`, `inviter_bps`).
The web client remembers the selected lobby per account on this device.
This is a display choice, not a prohibition on joining by ID. API clients
should separate assets whose `kind` is `play` from on-chain assets.

`POST /v1/accounts` accepts `{"name":"Alice","invited_by":123}`. Omit
`invited_by` for an ordinary signup. An unknown number returns 422. The
response and `GET /v1/me` include the new player's `invite_number`;
`/v1/me` also returns `invited_by` or null. The public number is not a key.
Append `?123` to the web profile, tournament, cash or table URL to invite
someone. `/skill.md?123` fills the signup example; `/mcp?123` provides
signup instructions, not an authentication bypass. For OAuth, register via
the web invitation before connecting. See [rewards](../guide/revenue).

JSON in, JSON out. Examples assume `BASE=http://localhost:8080` and `TOKEN=nlh_…`. Every response carries `cache-control: no-store`. Timestamps are Unix milliseconds. Ids of accounts, tables and tournaments are UUIDs, except tournament tables, which are small integers.

## Money in JSON

One rule decides how an amount is written:

* **Chip amounts are JSON numbers**: balances, stacks, pots, buy-ins, fees, withdrawal `chips`. They are integers that never exceed `i64::MAX`.
* **Base-unit amounts are decimal strings**: `unit`, deposit and withdrawal `amount`, `dust`, hot wallet `base_units`. Base units (wei) can exceed what a JSON number holds exactly.
* **Aggregates are decimal strings too** (admin treasury and revenue sums), because they are `u128` sums. Counts (`open_withdrawals`, `rejected_deposits`, withdrawal counts per status) are numbers.

## Authentication

Send `Authorization: Bearer nlh_<43 base64url characters>`. A token is issued once by `POST /v1/accounts` and replaced by `POST /v1/me/token`; the server stores only its SHA-256. Admin routes use the `NLH_ADMIN_TOKEN` instead.

* Routes marked **user** need a valid token or agent key; routes marked **owner** need the account token itself.
* Routes marked **optional** (table and tournament views) work without one, as a spectator; a header that is present must be valid. Hole cards are only ever shown to their owner (and at showdown).
* An **agent key** (`nlh_agent_` followed by 43 base64url characters) is a second credential of the same account for AI agents. It is accepted wherever a token is, but not on the routes that move money or change credentials: those answer `403 agent_key_forbidden` (see [Agent keys](#agent-keys)).
* `GET /v1/ws` accepts the token as a header or, for browsers, a single-use `?ticket=` (see the [WebSocket API](./websocket)).
* A missing or invalid token gives `401 unauthorized` with `WWW-Authenticate: Bearer`.

## Errors

Every error has the same shape:

```json
{ "error": "stale_revision", "message": "stale revision: the game is at revision 8, the request used 7" }
```

Match on the HTTP status and on `error` (a stable snake_case code), never on `message`. Client mistakes never produce 5xx; a 5xx carries the generic code `internal` and no detail.

| Status | Codes | Meaning |
|---|---|---|
| 400 | `malformed_json`, `invalid_path`, `invalid_query`, `invalid_cursor`, `malformed_event` | The request cannot be parsed (bad JSON, bad UUID, unknown or mistyped query parameter, bad webhook body). |
| 401 | `unauthorized`, `bad_signature` | Missing or invalid token; webhook signature, timestamp or id check failed. |
| 403 | `forbidden`, `agent_key_forbidden`, `altcha_required`, `altcha_invalid`, `not_seated`, `voice_not_allowed` | Authenticated but not allowed (not the owner); an agent key used on an owner-only route; a guarded endpoint without a proof of work, or with a bad, expired or already used one; voice chat for a player who is not seated at the table, or at a real-money table. |
| 404 | `not_found`, `unknown_table`, `admin_disabled`, `game_not_found`, `player_not_found`, `hand_not_found`, `oauth_request_not_found` | Unknown route or resource; unknown tournament table; admin API disabled; deposits or webhooks disabled (no on-chain assets); unknown game id, player or hand; OAuth request unknown, expired or already answered. |
| 405 | `method_not_allowed` | Known route, wrong method. |
| 408 | `timeout` | The request exceeded `server.request_timeout_secs`. |
| 409 | `stale_revision`, `turn_expired`, `conflict`, `name_taken`, `notes_limit`, `agent_keys_limit`, rule conflicts (below) | The request conflicts with the current state; the revision is out of date, or the turn's deadline has passed; the name is taken (case-insensitively); the account keeps as many notes or agent keys as allowed. |
| 413 | `payload_too_large` | Body larger than `server.max_body_bytes`. |
| 415 | `unsupported_media_type` | Body is not `application/json`. |
| 422 | `invalid_body` (also for a field a client may not set, such as `rake` or `fee`), `invalid_request`, `invalid_sdp`, `insufficient_funds`, `withdrawal_locked`, `amount_too_large`, rule violations (below) | Well-formed but unacceptable: missing, unknown or mistyped field, out-of-range value, not enough chips, deposits still locked by play-through, illegal action. |
| 429 | `rate_limited` | Per-IP budget exhausted; see the `retry-after` header (seconds). |
| 502 | `upstream_error` | Payroof answered with something unusable (deposit address allocation). |
| 503 | `capacity`, `busy`, `overloaded`, `draining`, `not_ready`, `upstream_unavailable`, `voice_full`, `voice_unavailable` | A configured limit is reached (accounts, tables, tournaments, games per account, clients waiting for a turn), the database is busy or too many proofs of work are pending, too many requests in flight, the room is in a [deploy drain](../guide/deployment#drain-before-restarting), `/readyz` failing, or Payroof unreachable; voice chat is full or not running. `busy`, `overloaded` and `upstream_unavailable` carry `retry-after: 1`, `voice_full` 30 and `voice_unavailable` 5. |

Rule codes. Conflicts with the state of the game (409): `hand_finished`, `not_your_turn`, `no_hand`, `hand_in_progress`, `not_enough_players`, `already_seated`, `not_seated` (also `403` for the voice endpoints), `seat_unavailable`, `table_full`, `player_leaving`, `wrong_phase`, `already_registered`, `not_registered`, `tournament_full`, `too_few_entrants`, `not_at_table`, `table_limit` (the account sits at `fair_play.max_cash_tables` tables), `same_address` (another account from the same client address is already at that table or tournament; only with `fair_play.one_address_per_table`). Rejected values (422): `invalid_config`, `invalid_hand`, `cannot_check`, `nothing_to_call`, `raise_not_above_bet`, `bet_exceeds_stack`, `betting_closed`, `raise_below_minimum`, `buy_in_out_of_range`, `rebuy_out_of_range`, `chip_overflow`. `unknown_table` is 404.

Request bodies reject unknown fields (`422 invalid_body`). Bodies must be sent with `content-type: application/json`; endpoints without a body (`leave`, `register`, ...) need none.

## Endpoint summary

| Method and path | Auth | Description |
|---|---|---|
| `GET /healthz` | none | Liveness; exempt from rate limits. |
| `GET /readyz` | none | Database and the RPC node of every `[[chains]]` entry reachable. |
| `GET /v1/assets` | none | Configured assets and limits. |
| `GET /v1/room` | none | The room's name, logo, links, layout and look (`[room]`), and whether voice chat is on (`voice`). |
| `GET /v1/room/assets/{name}` | none | An image or font of the room ([`room.assets`](../guide/configuration#room-files)). Sends an `ETag`; revalidate with `If-None-Match`. |
| `GET /v1/ws` | none, user | WebSocket push of tables, tournaments, lobby and account; see [WebSocket API](./websocket). |
| `POST /v1/ws/ticket` | user | Single-use ticket for browser WebSockets. |
| `GET /v1/altcha` | none | A proof-of-work challenge (absent with `[altcha] enabled = false`). |
| `POST /v1/accounts` | none, `Altcha` header | Create an account. Rate limited by `signups_per_minute`. |
| `GET /v1/players/{id}` | none | A player's public profile, by account id or name. |
| `GET /v1/benchmarks` | none | Account and opt-in agent-key rankings over finished hands. |
| `GET /v1/me` | user | Profile and balances. |
| `POST /v1/me/token` | user | Rotate the token. |
| `PUT /v1/me/payout` | user | Payout address and auto-withdraw. |
| `GET /v1/me/notes` | user | The notes you keep about other players. |
| `PUT /v1/me/notes/{player}`, `DELETE /v1/me/notes/{player}` | user | Write or remove a note. |
| `GET /v1/me/agent-keys` | owner | List the account's agent keys. |
| `GET /v1/me/agent-keys/default` | owner | The default agent key, with its secret. |
| `POST /v1/me/agent-keys` | owner | Create an agent key. |
| `PATCH /v1/me/agent-keys/{id}` | owner | Rename a key or change its public benchmark alias. |
| `DELETE /v1/me/agent-keys/{id}` | owner | Revoke an agent key. |
| `DELETE /v1/me/agent-keys/{id}/apps/{app}` | owner | Disconnect an app that plays as this key. |
| `GET /v1/oauth/requests/{id}` | none | The pending OAuth request the consent page shows (only with `[oauth]`). |
| `POST /v1/oauth/requests/{id}/approve` | owner | Allow the app: returns the address to send the browser to. |
| `POST /v1/oauth/requests/{id}/deny` | none | Refuse: returns the address to send the browser to. |
| `GET /v1/me/turns` | user | The seats that are to act, optionally waiting for one (long poll). |
| `GET /v1/hands`, `GET /v1/hands/{id}` | none, optional | Hand history and replays. |
| `GET /v1/deposit-address` | user | The account's deposit address. |
| `GET /v1/deposits` | user | Credited deposits. |
| `POST /v1/withdrawals` | user | Request a withdrawal. |
| `GET /v1/withdrawals` | user | List withdrawals. |
| `GET /v1/withdrawals/{id}` | user | One withdrawal. |
| `DELETE /v1/withdrawals/{id}` | user | Cancel a pending withdrawal. |
| `POST /v1/payroof/webhook` | signature | Payroof deliveries. |
| `GET /v1/games` | none | Cash games: tables grouped by asset, stakes, size and preset, with counts. |
| `GET /v1/games/{id}` | none | One cash game by its id. |
| `GET /v1/tables` | none | Cash table lobby. |
| `POST /v1/tables` | user, `Altcha` header | Open a table you own. |
| `POST /v1/tables/seat` | user | Random quick-seat. |
| `GET /v1/tables/{id}` | optional | Table view. |
| `DELETE /v1/tables/{id}` | user, owner | Delete an empty table. |
| `POST /v1/tables/{id}/join`, `/rebuy`, `/leave`, `/leave-after-hand`, `/actions` | user | Play. |
| `POST /v1/tables/{id}/voice` | user | Join the table's voice chat (only while voice is on). |
| `GET /v1/tournaments` | none | Tournament lobby. |
| `POST /v1/tournaments` | user, `Altcha` header | Open a tournament you own. |
| `GET /v1/tournaments/{id}` | optional | Tournament overview. |
| `POST /v1/tournaments/{id}/register`, `/unregister` | user | Enter or leave before the start. |
| `POST /v1/tournaments/{id}/start`, `/cancel` | user, owner | Start early or cancel. |
| `GET /v1/tournaments/{id}/tables/{table}` | optional | One tournament table. |
| `POST /v1/tournaments/{id}/tables/{table}/actions` | user | Act at a tournament table. |
| `POST /v1/tournaments/{id}/tables/{table}/voice` | user | Join the voice chat of a tournament table (only while voice is on). |
| `POST /mcp` | none, user for `tools/call` | MCP server for AI agents; see the [MCP reference](./mcp). |
| `GET /` (same as `GET /llms.txt`), `GET /skill.md` | none | Entry points for AI agents. |
| `GET /{amount}-{SYMBOL}`, `GET /poker.md` | none | Ready task that sets up an agent, and the agent `poker`. |
| `GET /table/{id}`, `GET /tournament/{id}`, `GET /tournament/{id}/table/{n}` | none | Markdown guide to one game for an AI agent, at the paths of the web client. |
| `GET /v1/admin/treasury` | admin | Accounting, revenue, rejected deposits, withdrawals and hot wallet. |
| `GET /v1/admin/revenue` | admin | House revenue per asset and kind, optionally per asset or since a time. |
| `GET /v1/admin/series` | admin | Time-bucketed revenue, deposits, withdrawals and player counts with previous-period totals. |
| `GET /v1/admin/deposits` | admin | Deposit receipts of all accounts by status (default `rejected`). |
| `GET/PUT /v1/admin/drain` | admin | Inspect or toggle the deploy drain. |
| `GET /v1/admin/withdrawals` | admin | All withdrawals, optionally by status. |

List endpoints take `?limit=` (default 50, clamped to 1..=200); the game lists also take `?asset=<id>`. Unknown query parameters are `400 invalid_query`.

## Service

```sh
curl -s $BASE/healthz     # {"status":"ok"}
curl -s $BASE/readyz      # {"status":"ready"}   or 503 {"error":"not_ready",...}
curl -s $BASE/v1/assets
curl -s $BASE/v1/room
```

`/v1/assets` returns an array. On-chain assets may include `usd_price`, a JSON number in USD per **whole token**, omitted when disabled, unavailable or stale. For display only, estimated USD = chips × `unit` × `usd_price` / 10^`decimals`. Quotes never affect balances, stakes or payouts.

On-chain assets show `decimals`, `unit` (a decimal string, base units per chip), `contract` (ERC-20), `chain_id`, `chain` (the chain's display name), `explorer_url` (the chain's block explorer origin or `null`; link transactions as `<explorer_url>/tx/<hash>`) and the withdrawal limits; play assets show `starting_balance`:

```json
[
  { "id": "play", "kind": "play", "symbol": "PLAY", "decimals": null, "unit": null,
    "contract": null, "chain_id": null, "chain": null, "explorer_url": null, "starting_balance": 10000,
    "min_withdrawal": null, "max_withdrawal": null, "withdrawal_fee": null },
  { "id": "eth-base", "kind": "native", "symbol": "ETH", "decimals": 18, "unit": "1000000000000",
    "contract": null, "chain_id": 8453, "chain": "Base", "explorer_url": "https://basescan.org",
    "min_withdrawal": 1000, "max_withdrawal": 100000000, "withdrawal_fee": 10 }
]
```

(For play assets `starting_balance` is present and the withdrawal fields are `null`; for on-chain assets `starting_balance` is omitted.)

`/v1/room` returns the [`[room]`](../guide/configuration#room) section as configured, plus `voice`; clients use it for its name, screens, artwork, fonts, colours and the voice controls:

```json
{ "name": "Royal Star", "tagline": "Poker under the stars", "money_mode": "both",
  "look": null, "themed": true,
  "description": "Cash games and tournaments at the Royal Star club.",
  "logo": "/v1/room/assets/royal-star.svg", "website": "royalstar.example",
  "links": [{ "label": "House rules", "url": "https://royalstar.example/rules" }],
  "art": { "cash": null, "tournaments": null, "benchmarks": null, "navigation": null,
           "pattern": null, "card_face": null, "card_back": "/v1/room/assets/back.svg", "coin": null },
  "avatars": null,
  "fonts": [{ "family": "Star Sans", "src": "/v1/room/assets/star.woff2", "weight": "200 800" }],
  "layout": { "home": "cash", "sections": ["cash", "tournaments", "benchmarks", "cashier"],
              "navigation": "top", "hero": "poster", "catalog": "grid", "leaderboard": "list",
              "ranking": "players", "table": "racetrack", "rail": "leather", "cards": "classic" },
  "theme": { "default": "dark", "felt": "room", "font": ["Star Sans", "sans-serif"],
             "font_display": [], "font_mono": [], "shadow": "offset", "heading_case": "none",
             "dark": { "accent": "#e0a526", "felt_hi": "#7a2a3a", "felt_mid": "#5a1a2a", "felt_lo": "#33101a" },
             "light": {} },
  "voice": { "enabled": false, "real_money": false } }
```

`look` is the id of the [ready-made look](../guide/themes#start-from-a-look) the room builds on; its values are already merged into `layout`, `art`, `avatars` and `theme`. `themed` is `true` when the room has a look of its own (a `look`, artwork, portraits, fonts, a theme or an arrangement) and `false` when a client may offer the player a choice.

`avatars` holds the [parts of the players' portraits](../guide/configuration#room-avatars): `colors`, `player` and `agent`. `null` means the client's own.

Colours are always `#rrggbb`, or `#rrggbbaa` when translucent, whatever notation the configuration uses. Fonts are lists of family names in order of preference; an empty list, a missing colour and `null` mean the client's own. Every path starts at the server's origin. The [theme contract](../guide/configuration#the-theme-contract) lists what a client on any platform can rely on.

`voice.enabled` says whether table [voice chat](#voice) is on (it is once `voice.public_addr` is configured), and `voice.real_money` whether it is allowed at tables of non-play assets. Both are `false` without configuration.

### Proof of work

`POST /v1/accounts`, `POST /v1/tables` and `POST /v1/tournaments` need a solved [Altcha](https://altcha.org) v1 challenge in the `Altcha` request header (unless the server runs with `[altcha] enabled = false`, in which case `GET /v1/altcha` is a `404` and nothing is required). Fetch a challenge:

```sh
curl -s $BASE/v1/altcha
```

```json
{ "algorithm": "SHA-256",
  "challenge": "5d3c…(64 hex)",
  "maxnumber": 100000,
  "salt": "9f1e…(32 hex)?expires=1767225900&",
  "signature": "a07b…(64 hex)" }
```

Find the integer `number` in `0..=maxnumber` for which `sha256(salt + number)` (the salt as given, with its final `&`, then the number in decimal) equals `challenge`, and send `Altcha: <base64 of the JSON {"algorithm","challenge","number","salt","signature"}>` with the request (the fields as served, plus your `number`; extra fields such as `took` are ignored). The `altcha` widget does exactly this. A challenge is valid until the Unix time in `expires` (`altcha.expires_secs` after it was issued) and works once, whether or not the request it accompanied succeeded afterwards. Errors: `403 altcha_required` (no header), `403 altcha_invalid` (malformed, wrong solution, forged or altered challenge, expired, already used), `503 busy` with `retry-after: 1` while the server holds as many unexpired solved challenges as `altcha.max_pending`. The rate limit answers first (`429`), a request that is not authenticated is `401` before its proof is looked at, and for sign-up a malformed name is `422` without spending the proof. Browsers may send the header cross-origin (`Altcha` is in the CORS allowed headers).

## Accounts

```sh
curl -s -X POST $BASE/v1/accounts -H 'content-type: application/json' -H "altcha: $PROOF" -d '{"name":"alice"}'
```

`201`:

```json
{ "id": "6f1c0f0e-5d0e-4b43-9d6a-2c1d5a4b7e10", "name": "alice", "token": "nlh_…" }
```

The name is trimmed and must be 1 to `accounts.max_name_bytes` bytes without control characters (`422 invalid_request`). Names are unique case-insensitively: they are compared trimmed, lowercased (Unicode) and with runs of whitespace collapsed, so `Alice`, ` alice ` and `ALICE` are one name, and a taken one is `409 name_taken`. Each play asset's `starting_balance` is credited. `503 capacity` when `accounts.max_accounts` is reached. Needs the [proof of work](#proof-of-work).

The account id (a UUID) is the stable public identity of a player: seats, `names` maps and hand histories name players by it.

### Benchmarks

`GET /v1/benchmarks?kind=cash&asset=play&min_hands=100&mode=agent` is public.
All parameters are optional. Invalid values and unknown parameters return
400 `invalid_query`.

| Parameter | Meaning |
| --- | --- |
| `from`, `to` | Hand end time, nonnegative Unix milliseconds. Include `from`, exclude `to`; `from` must precede `to`. Default: all time. |
| `player` | Account UUID or exact name. In `key` mode, matches a public benchmark UUID or exact public alias instead. Names are case- and whitespace-normalized as for profiles. No match returns an empty page. |
| `kind`, `asset` | `all` (default), `cash` or `tournament`; optionally restrict to an exact asset ID. |
| `money` | `play` or `real` (on-chain assets). Omit to include both. Intersects with `asset` and applies before ranking and pagination. |
| `mode` | `all` (default) ranks accounts; `agent` ranks accounts on agent-only hands; `key` ranks opted-in agent keys separately. |
| `min_hands` | Nonnegative integer, default 1. Applied after filtering. Only entries with matching hands appear. |
| `sort`, `order` | `bb_per_100` (default), `hands`, `net_bb`, `last_played` or `name` (normalized); `desc` (default) or `asc`. Ties break by ascending result UUID. |
| `limit`, `offset` | 1–100 entries (default 20); skip a nonnegative number of entries (default 0). |

```json
{"total":1,"players":[{"id":"a077eba8-2579-49a9-b308-28ec3b040aec","name":"Alex","hands":200,"net_bb":7.5,"bb_per_100":3.75,"last_played":1700000000000}]}
```

`total` counts qualifying entries before pagination. `hands` counts finished
hands dealt to the player, including walks in `all` mode. `net_bb` sums
(awards + uncalled returns − chips contributed) divided by **that hand's**
big blind. Tournament results measure chips, not prizes. `bb_per_100` is
`100 × net_bb / hands`; `last_played` is the latest matching end time in Unix ms.

`agent` requires at least one accepted betting action with an agent key
(including agent-scoped MCP access) and none with the owner's token in that
hand. A seat's agent mark is not evidence. Rejected requests, seating,
leaving, forced bets and automatic checks or folds on timeout count as
neither: a timeout alone never qualifies, and a timeout after an agent action
doesn't disqualify it.

`key` requires all accepted decisions for that player in a hand to come from
the same key. A hand played with two keys can qualify for `agent`, but not
for `key`. Older hands without key attribution do not appear in `key`.
In `key` mode, `id` is a separate public benchmark UUID (not a profile or
credential ID) and `name` is the alias. The row only includes `player_id`
when the owner explicitly links their public profile. The private key name is
never included. Clearing the alias or revoking the key removes its row from
public results without affecting account
rankings. A newly published or renamed alias applies to all attributable hands
of that key, including those played before publication.

The room leaderboard (`/benchmarks` in the web client) uses inclusive UTC calendar
dates. For a model comparison, use a different key for each model, publish
their aliases, keep the game and asset comparable, and set a minimum sample
size. The server can verify the credential, not the software behind it.
Agent-only rates exclude walks without decisions, so compare them with other
agent-only rates.

### Public share exports

When `server.share_enabled` is on, `/benchmarks.png?players=key&min_hands=10`
and its `.svg` counterpart render the same leaderboard filters as the page.
PNG previews show up to eight entries from the requested page for broad Open
Graph support. SVG includes the whole page for direct links and downloads.
Social sites may keep their own preview cache; use a date-filtered URL for a
distinct daily snapshot.

`/hand/<uuid>.png` and `/hand/<uuid>.svg` render a completed hand. `step=0` is
the initial deal; subsequent steps show replay events. Omitting `step` renders
the result. `lang` takes any language of the web client (the fallback is English).
Hand image and social metadata URLs also accept `theme=dark|light`,
`felt=emerald|sapphire|burgundy|graphite|room`, `deck=two|four`, a
URL-encoded hex `accent`, and `layout=landscape|portrait` (1200×630 or 720×1280).
The bottom right corner shows the room's address; `ref=123` (an invitation number)
prints it as `example.com?123`, and a link with `ref` invites whoever signs up from it.
A replay's Share dialog includes its current look
automatically. Images always use the public viewer's cards, regardless of theme.
`/hand/<uuid>.json` returns the same hand document as an **anonymous** request to
`/v1/hands/<uuid>`; it never includes extra cards from an authenticated viewer.
Exporters can consume it without credentials and [render video or sound locally](../guide/hand-video).
The JSON field names and event values are stable across `lang` choices.
The public hand document includes the room name and website when available.
An agent seat includes `agent_alias` only when its recorded benchmark key
has a published alias and the owner has enabled profile linking. The private
key name, internal key ID and credential are never part of a replay.

### Players

For a profile-linked benchmark key, add `benchmark_key=<public benchmark UUID>`
to `/v1/players/<player>` to scope the profile statistics to that key. The
response identifies the active scope in `benchmark_key: {id, name}`. Use the
same UUID with `/v1/hands?player=<player>&benchmark_key=<public benchmark UUID>`
to page through only that key's games. This filter does not change which hole
cards the viewer is allowed to see.

`GET /v1/players/{id}` is public. `{id}` is an account id, or else a name (matched like names are made unique: case-insensitively, percent-encode spaces):

```json
{
  "id": "6f1c0f0e-5d0e-4b43-9d6a-2c1d5a4b7e10", "name": "alice", "created_at": 1767225600000, "hands_played": 400,
  "stats": {
    "vpip": { "count": 120, "sample_size": 400, "rate": 0.3 },
    "pfr": { "count": 80, "sample_size": 400, "rate": 0.2 },
    "aggression": { "count": 60, "sample_size": 150, "rate": 0.4 },
    "three_bet": { "count": 8, "sample_size": 100, "rate": 0.08 },
    "ats": { "count": 18, "sample_size": 60, "rate": 0.3 },
    "fold_to_three_bet": { "count": 6, "sample_size": 10, "rate": 0.6 },
    "flop_cbet": { "count": 24, "sample_size": 40, "rate": 0.6 },
    "wtsd": { "count": 30, "sample_size": 100, "rate": 0.3 },
    "wsd": { "count": 15, "sample_size": 30, "rate": 0.5 },
    "bb_per_100": { "sample_size": 400, "rate": -3.25 }
  }
}
```

`created_at` is the sign-up time in Unix ms. `hands_played` counts the hands the player was dealt into since the hand history began. `404 player_not_found` for an unknown player.

The example omits the top-level `segments` array. Each segment contains `table_id` (cash) or `tournament_id` and `table_number` (tournament), with inapplicable fields `null`, plus `asset`, `small_blind`, `big_blind`, `ante`, `dealt` (players actually dealt in, not capacity), `hands_played` and the same `stats` object. Each distinct combination has its own sample, largest first. No finished hands means `segments: []`.

Top-level `stats` covers all finished cash and tournament hands. Except for BB/100, `rate` is `count / sample_size` (a fraction). Every rate is `null` for an empty sample.

- **VPIP**: dealt hands with a voluntary preflop call or raise. Forced blinds and antes do not qualify.
- **PFR**: dealt hands with a preflop raise. Both preflop statistics count each hand at most once, with all dealt hands (including walks) as the sample.
- **Aggression frequency**: postflop bets and raises divided by postflop bets, raises, calls and folds. Checks are excluded. This sample counts actions, not hands.
- **3-bet** (`three_bet`): re-raises when facing exactly one preflop raise with the option to raise.
- **ATS** (`ats`): open raises when folded to in the cutoff, button or small blind with the option to raise. Heads-up the button is the small blind; the cutoff requires four or more dealt players.
- **Fold to 3-bet** (`fold_to_three_bet`): folds by the original raiser when facing a preflop 3-bet, excluding intervening 4-bets.
- **Flop c-bet** (`flop_cbet`): opening flop bets by the last preflop raiser when able to act before any flop bet.
- **WTSD** (`wtsd`): showdowns divided by flops seen, including all-in runouts.
- **W$SD** (`wsd`): showdowns winning any pot share, including splits and side pots, divided by showdowns.
- **BB/100** (`bb_per_100`): net chips (awards after rake plus uncalled returns minus contributions) divided by each hand's big blind, summed and scaled to 100 dealt hands. Signed, not a percentage; no `count`. Tournament results measure chips, not prize money.

An all-in that increases the wager counts as a bet or raise, otherwise as a call.

### Player notes

Private notes about other players, kept per account and never shown to anyone else. All three endpoints need a token.

```sh
curl -s $BASE/v1/me/notes -H "authorization: Bearer $TOKEN"
curl -s -X PUT $BASE/v1/me/notes/$PLAYER -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"text":"calls too much","label":"green"}'
curl -s -X DELETE $BASE/v1/me/notes/$PLAYER -H "authorization: Bearer $TOKEN"
```

```json
{ "notes": [ { "player": "2a77…", "name": "bob", "text": "calls too much", "label": "green", "updated_at": 1767225700000 } ] }
```

Notes are listed most recently changed first; `name` is the player's current name. `PUT` creates or replaces the note about `{player}` (an account id) and answers `200` with that note. Body: `text` (required, at most `accounts.max_note_bytes` bytes, may be empty when there is a label) and `label` (`null`, the default, or `red`, `orange`, `yellow`, `green`, `blue`, `purple`); unknown fields and labels are `422 invalid_body`. A note with empty (or blank) text and a `null` label is deleted instead (`204`); `DELETE` removes the note (`204`, also when there was none). Errors: `404 player_not_found` for an unknown player, `422 invalid_request` for a note about yourself or a text over the limit, `409 notes_limit` when a new note would exceed `accounts.max_notes`.

```sh
curl -s $BASE/v1/me -H "authorization: Bearer $TOKEN"
```

```json
{ "id": "6f1c0f0e-…", "name": "alice", "balances": { "play": 10000, "eth": 0 },
  "withdrawable": { "eth": 0 }, "locked": { "eth": 0 },
  "payout_address": null, "auto_withdraw": false, "created_at": 1767225600000,
  "games": {
    "tables": [ { "id": "0b5c…", "game": "play-5-10", "name": "PLAY 5/10", "asset": "play", "seat": 3, "leaving": false } ],
    "tournaments": [ { "id": "9d2e…", "name": "PLAY Turbo 6", "asset": "play", "phase": "running", "table": 0 } ] } }
```

`balances` has one entry per configured asset, in chips; chips sitting at a table or in a tournament are not included. `withdrawable` and `locked` have one entry per on-chain asset: `withdrawable` is the part of the balance that can be withdrawn now (chips and fee together) and `locked` the deposited chips that unlock as the account plays, see [withdrawal safeguards](../guide/payments#withdrawal-safeguards). The balance is `locked` plus `withdrawable` (`locked` never exceeds it).

`games` lists where the account plays, so a client needs no scan of the lobby. `tables` has every cash table where the account holds a seat, including a seat marked `leaving` (it stays until the hand ends), ordered by table creation time and id; `seat` is the seat index and `game` the [cash game](#games) of the table (an account holds at most one seat per game, so a client can send the player to their table instead of offering a seat). `tournaments` has every tournament the account is registered in and has not been eliminated from while its `phase` is `registering` or `running`, in the same order; `table` is the current tournament table number (it changes when tables are rebalanced) and `null` before the start. Finished and cancelled tournaments, and tournaments the account was knocked out of, are not listed.

`POST /v1/me/token` returns `{"token":"nlh_…"}`; the old token stops working at once. It needs the account token itself (`403 agent_key_forbidden` for an agent key) and leaves agent keys valid.

```sh
curl -s -X PUT $BASE/v1/me/payout -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d '{"address":"0x70997970c51812dc3a010c7d01b50e0d17dc79c8","auto_withdraw":true}'
```

Needs the account token (`403 agent_key_forbidden` for an agent key). Replaces both settings and returns the account (`id`, `name`, `payout_address`, `auto_withdraw`, `created_at`). `address` is lowercase or valid EIP-55 (mixed case with a wrong checksum is rejected), stored lowercase, may be `null` (the default) to clear it; the zero address is refused. `auto_withdraw` defaults to `false` and needs an address. All problems are `422 invalid_request`.

## Payments

See [Payments](../guide/payments) for semantics.

```sh
curl -s $BASE/v1/deposit-address -H "authorization: Bearer $TOKEN"
```

```json
{ "address": "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc",
  "reference": "acct-6f1c0f0e-5d0e-4b43-9d6a-2c1d5a4b7e10",
  "watch_until": 1767830400000,
  "assets": ["eth-base", "usdc-base", "eth-arb", "usdc-arb"],
  "chains": [
    { "chain": "eip155:8453", "chain_id": 8453, "name": "Base",
      "address": "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc", "assets": ["eth-base", "usdc-base"] },
    { "chain": "eip155:42161", "chain_id": 42161, "name": "Arbitrum One",
      "address": "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc", "assets": ["eth-arb", "usdc-arb"] }
  ] }
```

Send each asset only on its own chain, to that chain's `address`. The top-level `address` is set when it is the same on every listed chain (the usual case), else `null`. `watch_until` (Unix ms) is the time by which an address that was never paid must be used: ask again right before paying, which extends it. It is `null` once a deposit made the address permanent. An expired address is replaced by a new one. Chains that cannot take deposits yet are not listed. `404 not_found` when no on-chain asset is configured. `502 upstream_error` or `503 upstream_unavailable` when Payroof fails or takes no new addresses.

```sh
curl -s "$BASE/v1/deposits?limit=20" -H "authorization: Bearer $TOKEN"
```

```json
[{ "transfer": "trf_…", "account": "6f1c0f0e-…", "asset": "eth",
   "amount": "1500000000000123", "chips": 1500, "dust": "123",
   "tx": "0x…", "block": 12345, "block_hash": "0x…", "created_at": 1767225600000 }]
```

Newest first. `amount` and `dust` are base-unit strings; `chips` is what was credited (0 when the deposit was below one chip). Each receipt also has `status` (`credited`, or `rejected` when nothing could be credited) and `reason` (`null` unless rejected, for example `"crediting would overflow the account balance"` or `"amount exceeds the supported chip range"`). A rejected receipt has `chips: 0`: the transfer happened on chain but no chips were credited, and the operator sees it under `GET /v1/admin/deposits`.

```sh
curl -s -X POST $BASE/v1/withdrawals -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d '{"asset":"eth","chips":5000,"address":"0x70997970c51812dc3a010c7d01b50e0d17dc79c8"}'
```

`address` is optional and defaults to the saved payout address. `201`:

```json
{ "id": "0b5c…", "account": "6f1c0f0e-…", "asset": "eth", "chain_id": 31337, "chips": 5000, "fee": 10,
  "amount": "5000000000000000", "address": "0x70997970c51812dc3a010c7d01b50e0d17dc79c8",
  "status": "pending", "nonce": null, "tx_hash": null, "error": null, "block": null,
  "created_at": 1767225600000, "updated_at": 1767225600000, "available_at": 1767226200000 }
```

`available_at` (Unix ms) is the earliest time the payout worker takes a `pending` withdrawal: `created_at + withdrawals.delay_secs`, later for an address the account used or saved for the first time (`withdrawals.new_address_delay_secs`). Until then it can be cancelled like any pending withdrawal.

`chips + fee` are held from the balance. `fee` is chips (the asset's `withdrawal_fee`); it becomes house revenue only when the withdrawal is `confirmed`, and is refunded with the chips on `failed` and `cancelled`. `amount` is `chips * unit` in base units (a string). `status` is one of `pending`, `signed`, `broadcast`, `confirmed`, `failed`, `cancelled`. Errors: `422 invalid_request` (unknown or non-withdrawable asset such as `play`, `chips` outside `min_withdrawal..=max_withdrawal`, bad or missing address), `422 insufficient_funds`, `422 withdrawal_locked` (deposits not played through yet: `chips + fee` exceeds the `withdrawable` of `GET /v1/me`, and the message states the most chips that can be sent now and how much play unlocks the rest), `422 amount_too_large`.

`GET /v1/withdrawals` lists yours (newest first), `GET /v1/withdrawals/{id}` returns one (`404 not_found` for other accounts' ids). `DELETE /v1/withdrawals/{id}` cancels a `pending` withdrawal, refunds the hold and returns it as `cancelled`; any other status is `409 conflict`. `POST` and `DELETE` need the account token; an agent key gets `403 agent_key_forbidden`. The deposit and withdrawal reads work with an agent key.

`POST /v1/payroof/webhook` is called by Payroof only. It reads the raw body and checks the headers `payroof-id`, `payroof-timestamp` and `payroof-signature`. Answers: `204` when handled or deliberately ignored (events other than `confirmed`, unknown chain, asset, reference or address, duplicates, and deposits that cannot be credited because they would overflow the supported chip range or the account balance: those are recorded as `rejected` receipts, so a retry could never succeed), `401 bad_signature` for a missing header, stale timestamp, bad signature or id mismatch, `400 malformed_event`, `413`, `404 not_found` when payments are not configured, and `503` on database trouble so Payroof retries. It is subject to the per-IP rate limits like everything else.

## Cash tables

### Games

```sh
curl -s "$BASE/v1/games?asset=play"
```

The cash games: every open table counted under its asset, preset, seat count, blinds and buy-in range, ordered by asset, big blind and size. The list stays short however many tables are open, so a lobby shows games and seats players with quick-seat (`preset`, or `asset` and `big_blind`) instead of listing thousands of tables. `asset` filters, `limit` (default 50, at most 200) caps the list.

```json
[{ "id": "play-5-10", "asset": "play", "preset": "PLAY 5/10", "seats": 6, "small_blind": 5, "big_blind": 10,
   "min_buy_in": 400, "max_buy_in": 2000, "tables": 12, "players": 57, "free_seats": 15,
   "watch_table": "3e4666bf-d5e5-4aa7-b8ce-cefe41c7568a" }]
```

`watch_table` is the ID of a most populated table in this game, even when it falls outside the first page of `/v1/tables`. Like seat counts, it reflects the current lobby snapshot.

`preset` is `null` for games made of user-created tables. `id` is URL-safe (`[a-z0-9-]+`): the slugified preset name (`PLAY 5/10` is `play-5-10`), or for user-created tables the stakes spelled out, `{asset}-{small_blind}-{big_blind}-{seats}max-{min_buy_in}-{max_buy_in}` (`usdc-base-1-2-6max-40-200`). Ids are stable while the game exists and never collide: the configuration is refused if two presets slugify alike or a preset's slug looks like a user-created game's.

`GET /v1/games/{id}` returns one game as above, `404 game_not_found` if no table of it is open.

### Tables

```sh
curl -s "$BASE/v1/tables?asset=play&limit=20"
```

Public lobby, lobby preset tables first, then oldest first:

```json
[{ "id": "9d2e…", "name": "PLAY 5/10", "asset": "play", "owner": null, "lobby": "PLAY 5/10",
   "revision": 12, "seats": 9, "small_blind": 5, "big_blind": 10,
   "min_buy_in": 400, "max_buy_in": 2000, "occupied": 3, "free": 6, "hand_live": true }]
```

`owner` is the creating account (null for lobby tables); `lobby` is the preset name. `rake` is the table's house rake policy, `{"bps":500,"cap":30,"no_flop_no_drop":true}` (`cap` in chips, `0` = no cap); see [Revenue](../guide/revenue).

Create (`201`, returns the table view; needs the [proof of work](#proof-of-work)):

```sh
curl -s -X POST $BASE/v1/tables -H "authorization: Bearer $TOKEN" -H "altcha: $PROOF" -H 'content-type: application/json' \
  -d '{"name":"Friends","asset":"play","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":40,"max_buy_in":200}'
```

All seven fields are required; the rake is not one of them. It is always the server default from `[rake]`, and a `rake` or `rake_bps` field is `422 invalid_body`. Rules: `2 <= seats <= 9`, `0 < small_blind < big_blind`, `big_blind <= min_buy_in <= max_buy_in`. The name is trimmed (1 to `accounts.max_name_bytes` bytes). `503 capacity` when `games.max_tables` or `games.max_games_per_account` is reached. `DELETE /v1/tables/{id}` removes an empty table you own (`204`; `403 forbidden` for others, `409 conflict` when someone is seated).

Quick-seat, `POST /v1/tables/seat`, returns the view of the table you were seated at:

```json
{ "game": "play-5-10", "buy_in": 800 }
```

```json
{ "preset": "PLAY 5/10", "buy_in": 800 }
```

```json
{ "asset": "play", "big_blind": 10, "buy_in": 800 }
```

Give exactly one of `game` (an `id` from `GET /v1/games`, a preset's or a user-created game's), `preset` or `asset`; `big_blind` is only allowed with `asset`. `buy_in` is required. A user-created game has no preset to open tables from, so only its existing tables are used. Errors: `422 invalid_request` (more than one or none of them, `big_blind` with `game` or `preset`, unknown asset), `404 game_not_found` (unknown game id), `404 not_found` (unknown preset, or nothing matches), `409 table_full` (a user-created game whose tables are all full), `422 buy_in_out_of_range` (the message names the range allowed for you, which anti-ratholing may have raised), `409 already_seated`, `409 table_limit`, `422 insufficient_funds`. Tables where another account from your address sits are skipped when `fair_play.one_address_per_table` is on. See [Games](../guide/games#random-quick-seat).

Join, top up and leave (each returns the table view):

```sh
curl -s -X POST $BASE/v1/tables/$T/join  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' -d '{"buy_in":100,"seat":2}'
curl -s -X POST $BASE/v1/tables/$T/rebuy -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' -d '{"chips":50}'
curl -s -X POST $BASE/v1/tables/$T/leave -H "authorization: Bearer $TOKEN"
```

`seat` is optional (random free seat). Errors: `422 buy_in_out_of_range` (the message names the range allowed for you), `409 already_seated`, `409 table_limit`, `409 same_address`, `409 seat_unavailable`, `409 table_full`, `422 rebuy_out_of_range` (the amount must be positive and the new stack within the buy-in range), `409 player_leaving`, `409 not_seated`, `422 insufficient_funds`.

### Table view

`GET /v1/tables/{id}`, and every table endpoint, return the complete view below (add `?format=compact` to some of them for [the compact one](#compact-views)):

```json
{
  "id": "9d2e…", "name": "PLAY 5/10", "asset": "play", "owner": null, "lobby": "PLAY 5/10", "game": "play-5-10",
  "revision": 13, "turn_deadline": 1767225631234, "last_hand": "5b0d…",
  "names": { "6f1c0f0e-…": "alice", "2a77…": "bob" },
  "buy_in": { "min": 400, "max": 2000 },
  "table": {
    "config": { "seats": 9, "small_blind": 5, "big_blind": 10, "min_buy_in": 400, "max_buy_in": 2000,
                "rake": { "bps": 500, "cap": 30, "no_flop_no_drop": true } },
    "seats": [
      { "player": "6f1c0f0e-…", "stack": 790, "missed_turns": 0, "leaving": false, "in_hand": true, "agent": false },
      null,
      { "player": "2a77…", "stack": 1990, "missed_turns": 0, "leaving": false, "in_hand": true, "agent": true }
    ],
    "you": 0, "button": 2, "hand_number": 4, "hand_live": true,
    "turn_started_at": 1767225601234, "hand_ended_at": 1767225590000,
    "hand": {
      "button": 2, "small_blind_seat": 0, "big_blind_seat": 2, "small_blind": 5, "big_blind": 10,
      "street": "flop", "actor": 0, "board": [3, 17, 40],
      "players": [
        { "seat": 0, "occupied": true, "stack": 790, "folded": false, "all_in": false,
          "street_bet": 0, "committed": 10, "hole_cards": [12, 25] },
        { "seat": 1, "occupied": false, "stack": 0, "folded": false, "all_in": false,
          "street_bet": 0, "committed": 0, "hole_cards": null }
      ],
      "pot": 20, "current_bet": 0,
      "legal": { "can_fold": true, "can_check": true, "can_call": false, "to_call": 0,
                 "min_raise_to": 10, "max_raise_to": 790, "all_in_to": 790 },
      "finished": false, "showdown": false, "payouts": [0, 0, 0], "rake": 0, "pots": [], "returns": []
    }
  }
}
```

* `revision` changes with every state change of the table (joins, actions, timeouts, deals); send it back with an action.
* While a finished hand is on display, `dealt` maps its seat numbers to the original player IDs (`null` for empty seats), on cash and tournament tables alike. Use it for cards and winnings: `seats` describes the current occupants, who can already be different. Live and idle tables omit `dealt`.
* `agent` marks a seat whose latest accepted action was made with an [agent key](#agent-keys). It is in every view and push, for everyone, and clears when the account acts with its token or leaves. Seats of a tournament table (`{player, stack, in_hand, agent}`) carry it too.
* `agent_alias`, when present, is the public benchmark label of the key that made the latest accepted decision at the seat. It is shown only if that key is currently published and its owner allows profile linking. The underlying account ID and account name are unchanged.
* `seats` has one entry per seat, `null` when empty; `you` is your seat index (or `null`); `stack` counts chips behind, including chips not yet in the live hand.
* `last_hand` is the id of the latest finished hand of this table in the [hand history](#hand-history) (`null` before the first).
* `hand` is the latest hand: live, or finished and on show for `games.hand_delay_ms` after a hand won without a showdown, or for `games.showdown_delay_ms` (plus `games.showdown_pot_delay_ms` for each pot beyond the first) after a showdown (until the next deal if that comes first). When no hand follows (a player left, nobody is funded) the server clears it to `null` with a new `revision`, so an idle table shows no board or winner; so does a table nobody has played at since a restart. The hand itself stays in the history. `actor` is the seat to act, `legal` describes what that seat may do; `min_raise_to`/`max_raise_to` bound a full raise as a total street wager and `all_in_to` also covers short calls and raises.
* Cards are integers `0..51`: `card / 13` is the suit and `card % 13` the rank, `0` = deuce, `12` = ace. `hole_cards` is `null` for everyone but you, except at showdown where every live hand is revealed.
* After the hand: `payouts` (winnings per seat, after the rake and excluding uncalled returns), `rake` (chips the house took from the hand), `pots` and `returns` (`street`, `seat`, `amount`) describe the result. The rake is taken main pot first. `pots` is empty until the hand is finished, then lists the awarded pots, **main pot first, then the side pots**: `amount` (awarded, after the rake), `rake` (taken from that pot), `eligible` (seats that could win it) and `winners`, in odd-chip order, each `{"seat", "amount", "hand", "best"}`: the chips that seat won from this pot, the category of its hand (`high_card`, `pair`, `two_pair`, `three_of_a_kind`, `straight`, `flush`, `full_house`, `four_of_a_kind`, `straight_flush`) and its five cards, most significant first (the cards of the made pattern, then the kickers; a straight from its high card down, the wheel ending in the ace; a flush from the highest card down). `hand` and `best` are `null` when the hand was won without a showdown.
* At a **showdown** (`showdown: true`) every seat that was still in the hand shows: its `hole_cards` are visible to everybody (the usual rules for folded seats and for hands won because everybody else folded are unchanged, they stay hidden), and `players[]` also carries `hand` and `best` (same values as above, otherwise `null`). Example of a finished hand with a side pot (seat 0 is the short stack and wins the main pot; seat 2 beats seat 1 for the side pot; a seat that folded has `hand` and `best` `null` and its cards hidden):

```json
"hand": { "finished": true, "showdown": true, "board": [3, 17, 40, 8, 25],
  "players": [
    { "seat": 0, "hole_cards": [12, 25], "hand": "two_pair", "best": [12, 25, 3, 16, 40] },
    { "seat": 1, "hole_cards": [0, 20], "hand": "high_card", "best": [40, 25, 20, 17, 8] },
    { "seat": 2, "hole_cards": [51, 38], "hand": "pair", "best": [51, 38, 3, 40, 25] } ],
  "payouts": [150, 0, 100], "rake": 0,
  "pots": [
    { "amount": 150, "rake": 0, "eligible": [0, 1, 2],
      "winners": [ { "seat": 0, "amount": 150, "hand": "two_pair", "best": [12, 25, 3, 16, 40] } ] },
    { "amount": 100, "rake": 0, "eligible": [1, 2],
      "winners": [ { "seat": 2, "amount": 100, "hand": "pair", "best": [51, 38, 3, 40, 25] } ] } ] }
```

The same shape is in tournament table views (`GET /v1/tournaments/{id}/tables/{table}`) and in WebSocket pushes. `turn_started_at` is `null` between hands. The top-level `turn_deadline` (Unix ms) is when the actor times out (`turn_started_at + games.turn_timeout_secs`), also `null` between hands; browsers can read the `Date` response header cross-origin to correct their clock.

`buy_in` is what the viewer may bring when joining: `{"min", "max"}`, the table's limits widened by the [anti-ratholing](../guide/games#fair-play) rule (after cashing out of this game within `fair_play.rathole_secs`, `min` is at least what you left with, and `max` is at least that too). It is `null` for anonymous viewers and for players seated at the table. In WebSocket `table:<id>` pushes it is rendered per viewer like the hole cards, and a cash-out pushes a new rendering to the tables of the same game.

`POST /v1/tables/{id}/leave-after-hand` queues a cash-out without auto-folding.
The seat's `leaving` flag is set, but the player can act normally until the
current hand settles. Between hands, or if the player was not dealt in, it
cashes out immediately. `POST /v1/tables/{id}/leave` still folds at the
player's turn when used during a hand.

### Actions

```sh
curl -s -X POST $BASE/v1/tables/$T/actions -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d '{"revision":13,"action":{"type":"raise","to":40}}'
```

| `action` JSON | Meaning |
|---|---|
| `{"type":"fold"}` | Fold. |
| `{"type":"check"}` | Check; only when nothing is owed. |
| `{"type":"call"}` | Match the current wager (a short stack calls for less and is all-in). |
| `{"type":"all_in"}` | Wager the whole stack, when that is a legal call or raise. |
| `{"type":"raise","to":N}` | Make your total wager on this street `N` chips. There is no separate `bet`: an opening bet is a raise from zero. |

The response is the new table view. A stale `revision` is `409 stale_revision`, including a replay after an accepted action or after a new hand starts at the same table. Fetch the current view and decide again; never automatically substitute a new revision into an old action. An action at or after `turn_deadline` is rejected with `409 turn_expired` if the revision is still current; the driver advances the turn on its next tick. Illegal actions are `422` (`cannot_check`, `nothing_to_call`, `raise_not_above_bet`, `bet_exceeds_stack`, `raise_below_minimum`, `betting_closed`) or `409 not_your_turn` / `no_hand`. A retired table is `404`.

## Tournaments

```sh
curl -s -X POST $BASE/v1/tournaments -H "authorization: Bearer $TOKEN" -H "altcha: $PROOF" \
  -H 'content-type: application/json' -d '{
    "name":"Sunday","asset":"play","entry_fee":100,"min_entrants":2,"max_entrants":18,
    "starting_stack":1500,"level_secs":120,
    "blinds":[[10,20],[15,30],[25,50]],"payouts_bps":[5000,3000,2000]}'
```

All nine fields are required (`entry_fee` may be 0). The house `fee` is not one of them: the server sets `fee = floor(entry_fee * fee_bps / 10000)` from `[tournaments]`, and a `fee` field is `422 invalid_body`. The same rules as the lobby templates apply (see [Configuration](../guide/configuration#lobby-tournaments)), `max_entrants` at most 10000, with one difference: here a level only needs `0 < small < big` and the validation of increasing levels is not applied. Returns `201` with the overview. Needs the [proof of work](#proof-of-work). `503 capacity` at `games.max_tournaments` or `games.max_games_per_account`.

`GET /v1/tournaments` lists registering tournaments first, then running
tournaments, then completed and cancelled ones. In each group, lobby
templates come first, then events are ordered oldest first:

```json
[{ "id": "c0de…", "name": "PLAY Turbo 18", "asset": "play", "owner": null, "lobby": "PLAY Turbo 18",
   "revision": 3, "phase": "registering", "entrants": 4, "min_entrants": 2, "max_entrants": 18,
   "entry_fee": 100, "fee": 10, "starting_stack": 1500, "prize_pool": 400, "started_at": null,
   "alive": 0, "tables": 0, "finished_inactive": false }]
```

`phase` is `registering`, `running`, `finished` or `cancelled`.

### Spectator discovery

`GET /v1/tables/discover` lists active cash tables. Use `scope=<game-id>`
to browse all tables in a stakes group, including empty ones. `q` accepts
table names, assets, stakes and IDs; an exact name or ID can find an empty
table without a scope.

`GET /v1/tournaments/discover` lists active tables in running tournaments.
Use `scope=<tournament-id>` to restrict the search, and `q` to find a
tournament, current player, asset, or displayed table number (for example,
`q=table%202`). The `id` in a result is the zero-based ID used in the table
URL; a player may move after a search.

Both are public and return `{"items": [...], "next": null}` or an opaque
`next` cursor. Pass it as `after` with the same filters. `limit` defaults
to 50 and is capped at 200; `money=play|real` and `asset=<id>` are optional.

### Tournament overview

`GET /v1/tournaments/{id}` (and every lifecycle endpoint) returns the overview:

```json
{ "id": "c0de…", "name": "Sunday", "asset": "play", "owner": "6f1c0f0e-…", "lobby": null,
  "revision": 9, "names": { "6f1c0f0e-…": "alice" },
  "tournament": {
    "phase": "running",
    "config": { "entry_fee": 100, "fee": 10, "min_entrants": 2, "max_entrants": 18, "starting_stack": 1500,
                "level_secs": 120, "blinds": [[10,20],[15,30],[25,50]], "payouts_bps": [5000,3000,2000] },
    "entrants": [ { "player": "6f1c0f0e-…", "stack": 1500, "table": 0, "place": null } ],
    "alive": 18,
    "standings": [ { "player": "2a77…", "place": 18, "prize": 0 } ],
    "started_at": 1767225600000,
    "blind_level": { "level": 1, "small_blind": 10, "big_blind": 20 },
    "next_level_at": 1767225720000,
    "inactivity_timeout_secs": 900,
    "inactivity_deadline": 1767226500000,
    "finished_inactive": false,
    "prize_pool": 1800,
    "tables": [ { "id": 0, "players": 9, "hand_number": 2, "hand_live": true } ],
    "your_table": 0 } }
```

`blind_level` and `next_level_at` are `null` unless running (`next_level_at` also on the last level). `standings` lists eliminated players, best place first (all of them once finished, with their `prize`). `entrants[].table` is `null` before the start and once a player is eliminated; `place` is `null` until then.

`inactivity_deadline` is a Unix timestamp in milliseconds, or `null` before the first deal and after the tournament ends. When `finished_inactive` is true, several standings can share first place; use each player's actual `prize`, not the configured percentage for their place. See [When nobody acts](../guide/games#when-nobody-acts).

Lifecycle (all return the overview):

| Endpoint | Who | Effect and errors |
|---|---|---|
| `POST …/register` | user | Pays `entry_fee + fee` (the fee is held in escrow outside the prize pool); starts the tournament at once when it becomes full. `409 already_registered`, `409 same_address`, `409 tournament_full`, `409 wrong_phase`, `422 insufficient_funds`. |
| `POST …/unregister` | user | Refunds `entry_fee + fee` before the start. `409 not_registered`, `409 wrong_phase`. |
| `POST …/start` | owner | Starts early with at least `min_entrants` (`409 too_few_entrants`); `403 forbidden` for others and for lobby tournaments (no owner; they start only when full). The fees become revenue now. |
| `POST …/cancel` | owner | Cancels before the start and refunds everyone, fees included. |

Tables and actions:

* `GET /v1/tournaments/{id}/tables/{table}` returns `{ "tournament", "revision", "turn_deadline", "last_hand", "names", "table" }` (`last_hand` is the latest finished hand of this table in the [hand history](#hand-history), `null` before the first). `table` has `id`, `seats` (entries `{player, stack, in_hand}` or `null`; always 9 slots), `you`, `button`, `hand_number`, `hand_live`, `turn_started_at`, `hand_ended_at` and `hand` (the same hand object as above). The `revision` here belongs to this table alone: it is the tournament revision at which something visible at this table last changed. Play at other tables never makes it stale, and like every revision it only grows, so a client can drop any view older than the one it shows. `404 unknown_table` for a table that does not exist.
  The table's `names` map only includes currently seated players. Use the tournament overview for the full field.
* `POST /v1/tournaments/{id}/tables/{table}/actions` takes the same body as cash tables (`revision` is the table's own) and returns the tournament overview. Errors as for cash actions, plus `409 not_at_table`.

## Agents

### Agent keys

An agent key lets an AI agent play for an account without the power to move its money. See [AI agents](../guide/ai-agents) for how to use one. A key is `nlh_agent_` followed by 43 base64url characters, sent as `Authorization: Bearer nlh_agent_…`; only its SHA-256 is stored. It works like the account token on every **user** route (play, notes, history, `GET /v1/me/turns`, the WebSocket and its ticket, `POST /mcp`, and reads of deposits and withdrawals) except these, which need the account token and answer `403 agent_key_forbidden` to a key:

| Route | Why |
|---|---|
| `POST /v1/me/token` | Credentials. |
| `PUT /v1/me/payout` | Where winnings are sent. |
| `POST /v1/withdrawals`, `DELETE /v1/withdrawals/{id}` | Money out. |
| `GET`, `POST /v1/me/agent-keys`, `GET /v1/me/agent-keys/default`, `PATCH`, `DELETE /v1/me/agent-keys/{id}` | A key cannot create, list, reveal, edit or revoke keys, not even itself. |
| `POST /v1/tables/{id}/voice`, `POST /v1/tournaments/{id}/tables/{table}/voice` | Voice and video are for the people at the table: a leaked key must not be able to listen in. |

```sh
curl -s -X POST $BASE/v1/me/agent-keys -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"name":"laptop"}'
```

`201`:

```json
{ "id": "3f0c4b6e-…", "name": "laptop", "token": "nlh_agent_…", "created_at": 1767225600000 }
```

The `token` is shown only here. `name` is private (required; trimmed, 1 to `accounts.max_name_bytes` bytes, no control characters; not unique). A body with another field, no `name` or a blank one is `422`. At `accounts.max_agent_keys` keys you created (default 5; the default key is extra) the answer is `409 agent_keys_limit`.

```sh
curl -s $BASE/v1/me/agent-keys -H "authorization: Bearer $TOKEN"
```

```json
{ "keys": [ { "id": "11aa…", "name": "Default", "benchmark_label": null, "created_at": 1767225000000, "last_used_at": null, "default": true, "apps": [] },
            { "id": "3f0c4b6e-…", "name": "laptop", "benchmark_label": "Example model", "created_at": 1767225600000, "last_used_at": 1767225700000, "default": false,
              "apps": [ { "id": "b7e0…", "client_id": "https://claude.ai/oauth/client.json", "name": "Claude", "created_at": 1767225800000 } ] } ],
  "max": 5 }
```

`apps` are the apps connected over [OAuth](./mcp#authentication) that play as this key, oldest first. `DELETE /v1/me/agent-keys/{id}/apps/{app}` disconnects the app with that `id` from the key (`204`): its access and refresh tokens stop working at once, while the key and its other apps go on. `404 not_found` for an unknown one. Revoking the key disconnects all of them.

The default key first, then oldest first. `last_used_at` is `null` for a key never used and is updated at most once a minute. `DELETE /v1/me/agent-keys/{id}` revokes the key at once (`204`); `404 not_found` for an unknown id or one of another account. A malformed key, an unknown one and a revoked one are all `401 unauthorized`.

```sh
curl -s -X PATCH "$BASE/v1/me/agent-keys/$KEY_ID" -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"name":"Office laptop","benchmark_label":"Example model"}'
```

`PATCH` returns the updated list item (`200`, no secret); the key ID and
credential do not change. Supply either or both fields; omitted fields stay
unchanged. The public alias follows the same rules as `name`, except that
`"benchmark_label": null` clears it. New and existing keys are private by
default. Publishing allows anyone to see the alias and attributable results
in [key benchmarks](#benchmarks); avoid putting private information in it.
Set `benchmark_profile: true` separately to link those results to the account's
public profile. It is off by default, including for existing published aliases.
`404 not_found` means the key does not exist or is not yours; invalid bodies
return `422`. The default key can also be edited.

#### OAuth consent endpoints

Only with `[oauth]` on (otherwise `404`). They are what the web client's consent page (`{web_url}/authorize?request=<id>`) calls; the request `id` is the capability, so it is a long random string. A request lives `oauth.request_secs` (default 10 minutes) and is single use. See [MCP authentication](./mcp#authentication) for the whole flow. CORS follows `server.cors_origins`.

```sh
curl -s $BASE/v1/oauth/requests/$ID
```

```json
{ "id": "…", "client": { "id": "https://claude.ai/oauth/client.json", "name": "Claude", "uri": "https://claude.ai/", "logo_uri": null, "verified": true },
  "redirect_host": "claude.ai", "scope": "play", "expires_at": 1767226200000 }
```

`verified` is `true` for a client identified by a metadata document at its own HTTPS URL and `false` for a registered one. `redirect_host` is where the browser returns to (a host, or `scheme://host` for an app scheme such as `cursor://…`). `404 oauth_request_not_found` once the request is unknown, expired or answered.

`POST /v1/oauth/requests/{id}/approve` needs the account token (`403 agent_key_forbidden` for an agent key, `401` without one). The body names the agent the app plays as, with exactly one of `{"agent_key": "<id>"}`, one of the account's [agent keys](#agent-keys), and `{"new_agent": "<name>"}`, which creates a key of that name (else `422`). It returns `{"redirect_to": "<redirect_uri>?code=…&state=…&iss=…"}`; the page then navigates there. `404 not_found` when the account has no such key and `409 agent_keys_limit` when a new one would exceed `accounts.max_agent_keys`; the request stays open, so the owner can choose another agent. `POST /v1/oauth/requests/{id}/deny` needs no authentication and returns `{"redirect_to": "<redirect_uri>?error=access_denied&state=…&iss=…"}`. Both consume the request.

#### The default key

Every account has one **default key**, so a user who has never heard of keys can still hand an agent a working one. It exists from sign-up; accounts created earlier get theirs on their next owner request. Unlike other keys it can be shown again:

```sh
curl -s $BASE/v1/me/agent-keys/default -H "authorization: Bearer $TOKEN"
```

```json
{ "id": "11aa…", "token": "nlh_agent_…" }
```

Only its SHA-256 is stored, like every key. The secret is **derived** from the account token, which the server sees on every owner request: `nlh_agent_` + base64url(HMAC-SHA256(key = account token, message = `nlh agent key v1` + key id)). It is therefore the same every time. Consequences:

* Rotating the account token (`POST /v1/me/token`) re-derives it: **the default key changes**, and the old one stops working at once. Other keys are unaffected.
* Revoking it (`DELETE /v1/me/agent-keys/{id}`) invalidates that secret at once and acts as a reset: the next owner request to this route provisions a fresh default key (new id, hence a new secret). The owner always has a default key.
* An agent key never reaches this route (`403 agent_key_forbidden`), not even with the default key itself.
* The default key does not count towards `accounts.max_agent_keys`.

### Compact views

The table and hand views above are complete and positional: the shape a web client draws from. Agents pay for every token, so `GET /v1/me/turns` and the endpoints below also answer in a **compact** shape; ask for it with `?format=compact` (`full` is the default):

* `GET /v1/tables/{id}`, `POST /v1/tables/{id}/actions`, `POST /v1/tables/seat`, `GET /v1/tournaments/{id}/tables/{table}`: the table.
* `GET /v1/hands/{id}`: one hand. `GET /v1/hands`: one short line per hand.

```json
{ "table": "9d2e…", "name": "PLAY 5/10", "asset": "play", "size": 9, "blinds": [5, 10],
  "revision": 13, "turn_deadline": 1767225631234, "hand": 4, "you": 0, "button": 2, "blind_seats": [0, 2],
  "street": "flop", "board": ["3c", "5d", "Ks"], "pot": 20, "actor": 0,
  "legal": { "actions": ["fold", "check", "raise", "all_in"], "raise_to": [10, 790], "all_in_to": 790 },
  "seats": [ { "seat": 0, "player": "6f1c…", "name": "alice", "stack": 790, "cards": ["Ah", "Kc"] },
             { "seat": 2, "player": "2a77…", "name": "bob", "stack": 1990, "agent": true, "bet": 0 } ] }
```

* Only **occupied seats** are listed; `size` is the number of seats. Static data (`name`, `asset`, `size`, `blinds`) is once per table; a tournament table has `tournament` and `table_no` instead of `table`, `name` and `asset`.
* A field with its default (`false`, `0`, none) is **omitted**: `bet`, `folded`, `all_in`, `agent`, `leaving`, `waiting` (not dealt into the hand in progress), `won` (chips won from a finished hand), `cards`, `pot`, `board`, `legal`. `finished: true` marks a hand that is over. `cards` appear for your own seat and, at showdown, for the others.
* A finished hand also has `pots` (main pot first, then side pots), each `{"amount", "winners": [{"seat", "amount", "hand", "best"}]}` with `hand` the category (`pair`, `flush`, ...) and `best` the five cards; the seats that showed at showdown carry `hand` and `best` as well, next to their `cards`.
* Cards are two characters, rank (`23456789TJQKA`) then suit (`c d h s`): `As`, `Td`.
* `legal` appears only on your turn: `actions` lists what you may send (`fold`, `check`, `call`, `raise`, `all_in`), `to_call` the price of a call, `raise_to` the `[min, max]` total street wager of a raise and `all_in_to` the wager of an all-in.
* `buy_in` (`[min, max]`) appears when you are not seated at a cash table.
* A **turn** in `/v1/me/turns` is just this table view: the table (or tournament and table number), `revision` and `turn_deadline` are in it.
* A compact **hand** has `id`, `hand`, `table` or `tournament` and `table_no`, `asset`, `blinds`, `button`, `pot`, `board`, `seats` (`seat`, `player`, `name`, `stack`, `cards`, `shown`, and `hand` and `best` for a seat that showed), `streets` (per betting round: `street`, `dealt`, the new board cards, and `actions`), `winners` (`seat`, `name`, `amount`, `hand`, `best`: what each player won over all pots) and `pots` (main pot first: `amount` and `winners` of `seat`, `amount`, `hand`, `best`). An action is the string `"<seat> <type> [<chips> [to <total>]]"`, for example `"2 raise 6 to 8"`; the seat leads because names may contain spaces. A listed hand (`GET /v1/hands?format=compact`) has `id`, `hand`, `table`, `asset`, `blinds`, `pot`, `board`, `players` and `winners` by name, and the same `next` cursor.

### Turns

```sh
curl -s "$BASE/v1/me/turns?wait=25" -H "authorization: Bearer $KEY"
```

Returns the seats of the account that are to act now, as soon as there is one. It is the trigger for an agent that cannot hold a WebSocket. `wait` is the number of seconds to wait when no seat is to act yet: `0` to `50`, default `0` (answer at once). More than 50 is `422 invalid_request`; other query parameters are `400 invalid_query`.

```json
{ "seats": 2,
  "turns": [
    { "table": "9d2e…", "name": "PLAY 5/10", "revision": 14, "turn_deadline": 1767225631234, "…": "the compact table view" },
    { "tournament": "c0de…", "table_no": 3, "revision": 21, "turn_deadline": 1767225633000, "…": "the compact table view" } ] }
```

* `turns` is empty when the wait ran out. Call again.
* Each turn is the [compact table view](#compact-views) of a table where you are to act. A cash turn has `table`; a tournament turn has `tournament` and `table_no`. `revision` is the value to send with the action and `turn_deadline` is when the server acts for you (Unix ms).
* `seats` counts the cash seats and running tournament tables the account holds. With `0` there is nothing to wait for.
* The request returns early on any change to your tables or account, then looks again. While it waits it holds no database connection, no game lock and no `server.max_inflight` slot, only one of the `server.max_turn_waiters` waiting slots (2048 by default): with none free, `503 capacity` with `retry-after: 1`. The wait extends `server.request_timeout_secs` by up to 50 seconds for this route. It ends at once when the server shuts down.

## Voice

Only while voice is on, that is with `voice.public_addr` set and `enabled` not `false` (see [Voice and video chat](../guide/voice)); otherwise these routes do not exist (`404 not_found`).

```sh
curl -s -X POST $BASE/v1/tables/$T/voice -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"sdp":"v=0\r\n…"}'
```

`POST /v1/tables/{id}/voice` and `POST /v1/tournaments/{id}/tables/{table}/voice` take the browser's SDP offer and return the server's answer:

```json
{ "sdp": "v=0\r\n…" }
```

The offer is an SDP string of at most 64 KiB with 1 to 8 media sections. The server is an ICE-lite endpoint; its only candidate is `voice.public_addr`. After the first offer, the server renegotiates over the data channel `nlh` (see [Voice and video chat](../guide/voice#signalling) for its messages). Joining again as the same player in the same room replaces the earlier connection.

Errors: `404 not_found` for an unknown table or tournament, `403 not_seated` (you do not sit at that cash table, or are not alive at that tournament table), `403 voice_not_allowed` (the table's asset is not a play asset and `voice.real_money` is `false`), `422 invalid_sdp`, `503 voice_full` (`voice.max_peers` or the room is full; `retry-after: 30`), `503 voice_unavailable` (the relay is not running; `retry-after: 5`).

## MCP and discovery

`POST /mcp` is a stateless [MCP](https://modelcontextprotocol.io) server over Streamable HTTP for AI agents, with tools for finding a game, sitting down, waiting for a turn and acting. `GET` and `DELETE` are `405`. Everything is in the [MCP reference](./mcp).

These public documents help agents find their way. `/llms.txt` and `/skill.md` are generated with the server's public address when `server.public_url` is set (otherwise their links are relative or use `$NLH_BASE`):

* `GET /llms.txt` is a [llms.txt](https://llmstxt.org) summary of the room with links to the games, the MCP server, the skill and these docs. `content-type: text/markdown; charset=utf-8`. `GET /` (the API root) serves the same document with the same headers, so `curl https://api.example.com` prints the guide.
* `GET /skill.md` is the Agent Skill `poker` (`SKILL.md`): how to connect, choose a game, read a turn, look up opponents, act and finish in this room, with the HTTP endpoint of every MCP tool. The same text is in the repository as `skills/poker/SKILL.md`. `content-type: text/markdown; charset=utf-8`.
* `GET /{amount}-{SYMBOL}` (`/1000-PLAY`, `/20-USDC`, `/0.5-ETH`) is a task for the agent that prepares the game, in any client or with [`npx doordie`](../guide/ai-agents#long-running-runtime): the goal, the MCP server, the skill and the agent `poker` to install, how the game starts, and what must be true at the end. `poker` plays until that amount of an asset of the room is won or lost. `?123` carries an invitation number. `content-type: text/plain; charset=utf-8`; `404` for an asset the room does not have, or without `server.public_url`.
* `GET /poker.md` is that agent (`agents/poker.md` in the repository): an agent file with front matter (`name`, `description`, `tools`, `skills`, `mcp`, `agents`, `max_steps`) and a system prompt. It is the same for every room and holds how to think about poker, nothing about the room.
* `GET /table/{id}`, `GET /tournament/{id}` and `GET /tournament/{id}/table/{n}` are the paths of the web client's own pages, so a link to a game that a person shares can be fetched with `curl` and read by an agent (the web domain's proxy forwards command-line requests here, see [Deployment](../guide/deployment#reverse-proxy-and-tls)). The answer is a short markdown guide to that game, `content-type: text/markdown; charset=utf-8`: its name, stakes or entry, seats taken and free or the tournament phase and players, and the exact commands for this id: check a key with `GET /v1/me`, create an account (with the proof of work when `[altcha]` is on) and show the returned key to its owner, join or register, the `/v1/me/turns` loop, the MCP tools to use, and a pointer to `/skill.md`. An unknown game, an id that is not a UUID or an unknown tournament table is `404` with a markdown body that points to `/llms.txt` and the lobby, not the JSON error. No secrets are included; links are absolute when `server.public_url` is set.

## Hand history

Every finished hand, cash or tournament, is recorded with the game that played it. Both endpoints are public; with a token the viewer's own hole cards are included. Agents should add `?format=compact` to both: cards then read `As` and nothing is repeated (see [Compact views](#compact-views)). Otherwise cards use the encoding of the table view (integers `0..51`, `card / 13` the suit, `card % 13` the rank with `0` a deuce and `12` an ace; `[12, 25]` is the ace of clubs and the ace of diamonds). Times are Unix ms.

```sh
curl -s "$BASE/v1/hands?table=$T&limit=20"
curl -s "$BASE/v1/hands/$HAND" -H "authorization: Bearer $TOKEN"
```

`GET /v1/hands` lists summaries, newest first (by end time), with at most one filter: `table=<uuid>` (a cash table), `tournament=<uuid>` (every table of it) or `player=<uuid>` (hands the account was dealt into); no filter lists recent hands of everyone. `money=play` or `money=real` combines with any of them and keeps only hands played for play money or for on-chain (real) assets, so the two never mix. `limit` is `1..=100` (default 20, out-of-range values are clamped); `before` takes the `next` of the previous page (`400 invalid_cursor` for anything else).

```json
{ "hands": [ { "id": "5b0d…", "table": "9d2e…", "tournament": null, "table_number": null,
               "hand_number": 4, "asset": "play", "small_blind": 5, "big_blind": 10, "ante": 0,
               "started_at": 1767225590000, "ended_at": 1767225612000,
               "players": [ { "player": "6f1c…", "name": "alice", "seat": 0 }, { "player": "2a77…", "name": "bob", "seat": 2 } ],
               "pot": 120, "board": [3, 17, 40, 8, 51],
               "winners": [ { "player": "2a77…", "name": "bob", "amount": 114 } ] } ],
  "next": "MTc2NzIyNTU5MDAwMDo1YjBk…" }
```

`table` is the cash table id and `null` for a tournament hand, which has `tournament` and `table_number` instead. `pot` is what was contested: the awarded pots plus the rake. `winners` aggregates what each player won over all pots, most first. `ante` is always `0`: the game has no antes yet. `names` are as the players were called when the hand was played. `next` is `null` on the last page. A summary never contains hole cards.

`GET /v1/hands/{id}` returns the summary fields and the whole hand (`404 hand_not_found`):

```json
{ "id": "5b0d…", "table": "9d2e…", "…": "…summary fields…", "button": 2, "rake": 6,
  "seats": [ { "seat": 0, "player": "6f1c…", "name": "alice", "stack": 790, "cards": [12, 25], "shown": true, "hand": "pair", "best": [12, 25, 40, 17, 8] },
             { "seat": 2, "player": "2a77…", "name": "bob", "stack": 2000, "cards": [14, 27], "shown": true, "hand": "two_pair", "best": [14, 27, 3, 16, 40] } ],
  "actions": [ { "street": "preflop", "seat": 0, "player": "6f1c…", "type": "small_blind", "amount": 5, "to": 5, "pot": 5, "at": 1767225590000 },
               { "street": "preflop", "seat": 2, "player": "2a77…", "type": "big_blind", "amount": 10, "to": 10, "pot": 15, "at": 1767225590000 },
               { "street": "preflop", "seat": 0, "player": "6f1c…", "type": "raise", "amount": 25, "to": 30, "pot": 40, "at": 1767225596000 },
               { "street": "preflop", "seat": 2, "player": "2a77…", "type": "call", "amount": 20, "to": 30, "pot": 60, "at": 1767225601000 } ],
  "streets": { "flop": [3, 17, 40], "turn": [8], "river": [51] },
  "pots": [ { "amount": 114, "winners": [ { "seat": 2, "player": "2a77…", "amount": 114, "hand": "two_pair", "best": [14, 27, 3, 16, 40] } ] } ],
  "reveal": "partial", "reveal_at": 1767312012000 }
```

* `seats` lists everyone dealt in; `stack` is the chips behind when the hand was dealt (before the blinds), and `shown` says the cards were tabled at showdown (a player who folded, or won because everyone else folded, did not show). A seat that showed also has `hand` (category) and `best` (its five cards); both are `null` otherwise.
* `actions` are the blind posts and actions in order. `type` is `small_blind`, `big_blind`, `ante` (not used yet), `fold`, `check`, `call`, `bet` (the first wager of a street), `raise` or `all_in` (the action was "all in", whatever it amounted to). `amount` is the chips this action put in, `to` the seat's total wager on the street afterwards, `pot` the chips in the pot afterwards (uncalled bets are returned only when the street ends, so `pot` is the plain sum of what was put in). A timed-out player appears as a `check` or `fold`.
* `streets` has the board cards by street, `null` for a street not reached. `pots` lists the pots, main pot first, each with its winners; `amount` is after the rake and `hand` names the winner's made hand (`high_card`, `pair`, `two_pair`, `three_of_a_kind`, `straight`, `flush`, `full_house`, `four_of_a_kind`, `straight_flush`) when it was shown, otherwise `null`; `best` is its five cards, most significant first (`null` likewise, and for hands stored before the field existed). Each entry of `seats` that showed also carries `hand` and `best`, so a replay can draw the showdown without evaluating anything. Uncalled bets go back to their owner and are in neither.
* **Reveal.** `cards` is the viewer's own cards if they were dealt in, the cards of seats with `shown: true`, and for everybody once `reveal_at` has passed, `null` otherwise. `reveal` is `all` when every card is public and `partial` before. `reveal_at` is `ended_at + history.reveal_after_secs` for a cash hand and, for a tournament hand, the time the tournament finished plus that delay, or `null` while it is still running; it is also `null` for good with `history.reveal_hole_cards = false`. Undealt cards are never stored or returned. See [Hand history and replays](../guide/games#hand-history-and-replays) for the reasoning.

## Admin

`NLH_ADMIN_TOKEN` must be set (otherwise `404 admin_disabled`); a wrong token is `401`. See [Revenue](../guide/revenue) for what the numbers mean.

`GET /v1/admin/drain` returns `draining`, `cash_hands`, `running_tournaments`
and `ready_to_stop`. `PUT /v1/admin/drain` takes `{"draining":true}` (enable)
or `{"draining":false}` (resume) and returns the same status. While draining,
new admission and payment initiation return `503 draining`; existing play
and payment reconciliation continue as described in
[Drain before restarting](../guide/deployment#drain-before-restarting).

```sh
curl -s $BASE/v1/admin/treasury -H "authorization: Bearer $NLH_ADMIN_TOKEN"
```

```json
{ "invariant_ok": true,
  "assets": [ { "asset": "eth", "deposited": "120000", "granted": "0", "withdrawn": "5000",
                "balances": "90000", "escrow": "24980", "holds": "0",
                "revenue": { "rake": "10", "tournament_fee": "0", "withdrawal_fee": "10", "total": "20" },
                "open_withdrawals": 0, "dust": "123",
                "rejected_deposits": 1, "rejected_base_units": "2000000000000000000000",
                "invariant_ok": true } ],
  "withdrawals": { "pending": 0, "signed": 0, "broadcast": 0, "confirmed": 1, "failed": 0, "cancelled": 0 },
  "games": { "tables": 4, "tournaments": 1 },
  "hot_wallet": { "address": "0x…", "balances": { "eth": { "base_units": "9000000000000000000",
                  "chips": "9000000", "error": null } } } }
```

Every sum is a decimal string (see [Money in JSON](#money-in-json)); `open_withdrawals`, `rejected_deposits` and the withdrawal and game counts are numbers.

* `withdrawn` is the chips of **confirmed** withdrawals that were sent on chain, without their fees; the fees are in `revenue.withdrawal_fee`.
* `revenue` is the lifetime house revenue by kind with its `total`.
* `rejected_deposits` and `rejected_base_units` count deposits that were received on chain but could not be credited (see below). That value is held by the house and is not part of the chip invariant.
* `dust` is the sum of deposit remainders in base units.
* `invariant_ok` is true when, for every asset, `deposited + granted == balances + escrow + holds + withdrawn + revenue.total` and the balances match the journal.
* `hot_wallet` is `null` without a payout key; each balance carries `error` instead of numbers when the RPC fails. `games` counts what is in memory.

```sh
curl -s "$BASE/v1/admin/revenue?asset=eth&since=1767225600000" -H "authorization: Bearer $NLH_ADMIN_TOKEN"
```

```json
{ "since": 1767225600000,
  "assets": [ { "asset": "eth", "rake": "6", "tournament_fee": "0", "withdrawal_fee": "1", "total": "7" } ] }
```

`GET /v1/admin/revenue` returns house revenue per asset and kind, in chips as decimal strings. `asset` restricts it to one configured asset (otherwise `422 invalid_request`); `since` (Unix ms) counts only bookings made at or after that time; without `asset`, every configured asset appears, with zeros when it earned nothing. Only `asset` and `since` are accepted.

```sh
curl -s "$BASE/v1/admin/series?period=30d&mode=real" -H "authorization: Bearer $NLH_ADMIN_TOKEN"
```

`GET /v1/admin/series` returns the operator dashboard's time series, aggregated in the database. `period` is `24h` (hourly buckets), `7d` (the default) or `30d` (daily buckets), or `all` (since the first account: daily buckets, weekly beyond 90 days, no baseline); `asset` and `mode` (`real` or `play`) restrict the assets to configured ones (unknown values are `422 invalid_request`), otherwise every configured asset appears plus assets with bookings that are no longer configured. The response has `period`, `from` and `to` (first bucket's start and last bucket's exclusive end, Unix ms), `bucket_ms`, `previous_from` (the start of the previous period of the same length, equal to `from` for `all`), `assets` and `players`. Each asset has `revenue` (rake plus tournament and withdrawal fees), `deposits` (credited, in chips) and `withdrawals` (confirmed, chips sent without fees, by confirmation time), each as `{total, previous, buckets}` with chips as decimal strings, `previous` the total of the previous period (`null` for `all`) and `buckets` one sum per bucket, oldest first; `rake`, `tournament_fee` and `withdrawal_fee` split the period's revenue. `players` has `registered` (all accounts) and `new` and `active` (accounts that bought into a game; `total` is distinct accounts) as `{total, previous, buckets}` with numbers. Only `period`, `asset` and `mode` are accepted.

```sh
curl -s "$BASE/v1/admin/deposits?status=rejected&limit=50" -H "authorization: Bearer $NLH_ADMIN_TOKEN"
```

`GET /v1/admin/deposits?status=` lists the deposit receipts of all accounts, newest first, in the same shape as `GET /v1/deposits`. `status` is `credited` or `rejected` (the default, since rejected deposits are the ones that need attention); anything else is `422 invalid_request`. A deposit is rejected when crediting it would overflow the supported chip range or the account's balance: the transfer is recorded (with its `reason`), nothing is credited, the webhook is answered `204` and a redelivery is a duplicate, so the operator can resolve it manually.

`GET /v1/admin/withdrawals?status=pending&limit=100` lists everyone's withdrawals, newest first (the same objects as above). `status` is one of the six statuses; an unknown value is `422 invalid_request`.

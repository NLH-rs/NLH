# MCP server

nlh is a [Model Context Protocol](https://modelcontextprotocol.io) server at `POST /mcp`. An AI agent plays through tools instead of raw HTTP. The tools call the same code as the [HTTP API](./api), so a tool and its endpoint cannot disagree. For setup in Claude, Cursor and Codex, and for how an agent should play, see [AI agents](../guide/ai-agents).

Examples assume `BASE=http://localhost:8080` and `KEY=nlh_agent_…` (an [agent key](./api#agent-keys); the account token works too).

## Transport

* **Streamable HTTP, stateless.** Every request is one JSON-RPC 2.0 message in a `POST` with `content-type: application/json`. The answer is one `application/json` response. There are no sessions (no `Mcp-Session-Id` is issued or needed) and no event stream.
* `GET /mcp` and `DELETE /mcp` are `405 method_not_allowed` with `Allow: POST`.
* A notification (a message without `id`, such as `notifications/initialized`) and a client response (a message with `result` or `error`) are answered `202` with no body.
* Batches (a JSON array) are refused with `400` and code `-32600`. Send one message per request.
* The `id` must be a string or a number.
* The server speaks the methods `initialize`, `server/discover`, `ping`, `tools/list` and `tools/call`. It declares only the `tools` capability. Any other method is code `-32601`.
* **Origin.** A request that carries an `Origin` header (a browser) is refused with `403` and `-32000` unless the origin is in `server.cors_origins` (or `*` is), or equals `server.public_url`. This is the DNS-rebinding protection the MCP specification asks for. Clients that are not browsers send no `Origin` and pass. The CORS preflight allows the headers `authorization`, `content-type`, `mcp-protocol-version` and `mcp-session-id`.
* **Limits.** The per-IP rate limits and `server.max_body_bytes` apply as for every route. `wait_for_turn` extends the request timeout by up to 50 s and uses a slot of the pool shared with [`GET /v1/me/turns`](./api#turns).

## Versions

Two families of revisions are supported. `server/discover` lists them:

| Revision | Style |
|---|---|
| `2026-07-28` | **Stateless.** No `initialize`. Every request names the version in `params._meta`. Results carry `"resultType": "complete"`. |
| `2025-11-25`, `2025-06-18`, `2025-03-26` | **`initialize`-based.** The client sends `initialize` and the server negotiates the version. Because the server keeps no state, later requests work without it and may carry `MCP-Protocol-Version`. |

### Stateless revision, `2026-07-28`

The version travels in `params._meta["io.modelcontextprotocol/protocolVersion"]`. The routing headers are optional, but when sent they are checked:

| Header | Must equal | Otherwise |
|---|---|---|
| `Mcp-Method` | the JSON-RPC `method` (any revision) | `400`, code `-32020` |
| `MCP-Protocol-Version` | the version in `_meta` | `400`, code `-32020` |
| `Mcp-Name` (`tools/call` only) | `params.name` | `400`, code `-32020` |

* A `_meta` version other than `2026-07-28` is `400` with code `-32022`.
* `initialize` is not a method of this revision: `404` with code `-32601` (as is any unknown method).
* `server/discover` describes the server. It needs no authentication.
* The header `MCP-Protocol-Version: 2026-07-28` without the `_meta` version is `-32020`.

### `initialize`-based revisions

`initialize` answers the client's `protocolVersion` if it is one of the three revisions above, and `2025-11-25` otherwise. It needs no authentication. A request without `_meta` is handled in this style. On any other method, an `MCP-Protocol-Version` header, if sent, must be one of the three revisions; any other value is `400` with `-32022`. `server/discover` is also answered here, with `resultType` included.

An unsupported version always gets:

```json
{ "jsonrpc": "2.0", "id": 1,
  "error": { "code": -32022, "message": "unsupported protocol version 1999-01-01",
             "data": { "supported": ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"],
                       "requested": "1999-01-01" } } }
```

## Authentication

Two modes, depending on whether [`[oauth]`](../guide/configuration#oauth) is on (it is when both `server.public_url` and `server.web_url` are set).

### With OAuth

The server follows the MCP authorization specification (revision 2026-07-28): it is the protected resource and its own authorization server, both at `server.public_url`. **Every** request to `/mcp`, whatever its method or message (`initialize`, `ping` and `tools/list` included), needs a valid credential. Without one the answer is `401` with the JSON-RPC code `-32001` and a challenge that tells the client where to start:

```
WWW-Authenticate: Bearer resource_metadata="https://api.example/.well-known/oauth-protected-resource/mcp", scope="play"
```

A token that was sent but is invalid, expired or revoked adds `error="invalid_token"`. A client that supports MCP authorization takes it from there, and the person only has to approve in the browser:

1. The client fetches `GET /.well-known/oauth-protected-resource/mcp` (RFC 9728) and then `GET /.well-known/oauth-authorization-server` (RFC 8414).
2. It identifies itself. Either its `client_id` is the HTTPS URL of a *client ID metadata document* (preferred; the server fetches it, checks that it names itself and lists the redirect URIs, and shows the app as verified), or it registers with `POST /register` (RFC 7591, public clients only, `token_endpoint_auth_method: "none"`; the app is then shown as unverified).
3. It opens `GET /authorize` in the browser with `response_type=code`, `client_id`, `redirect_uri`, `code_challenge` and `code_challenge_method=S256` (PKCE is required, `plain` is refused), `state`, `scope=play` and `resource=https://api.example/mcp` (the only resource: left out, it is implied; any other is refused with `invalid_target`). The server sends the browser on to the web client's consent page, `{web_url}/authorize?request=<id>`.
4. The person signs in or creates their player there and allows or denies. The browser returns to the client's `redirect_uri` with `code`, `state` and `iss` (RFC 9207), or `error=access_denied`.
5. The client exchanges the code at `POST /token` (form encoded, with the `code_verifier`) for an access token (`nlh_oat_…`, 1 hour by default) and a refresh token (`nlh_ort_…`, 90 days), and sends `Authorization: Bearer nlh_oat_…` to `/mcp`.

An error in the authorization request is returned to the `redirect_uri` with `error`, `error_description`, `state` and `iss`, except that an unknown client or a redirect URI the client did not register is shown on the web client's page instead: the server never redirects to an address it could not verify.

| Endpoint | Description |
|---|---|
| `GET /.well-known/oauth-protected-resource` and `/mcp` | RFC 9728: `resource` (`{public_url}/mcp`), `authorization_servers`, `scopes_supported` (`["play"]`), `bearer_methods_supported`, `resource_name`, `resource_documentation`. |
| `GET /.well-known/oauth-authorization-server` | RFC 8414: endpoints, `code_challenge_methods_supported: ["S256"]`, `token_endpoint_auth_methods_supported: ["none"]`, `client_id_metadata_document_supported`, `authorization_response_iss_parameter_supported`; `registration_endpoint` unless `oauth.registration = false`. |
| `POST /register` | RFC 7591 dynamic registration. `201` with a random `client_id` and no secret. |
| `GET /authorize` | Starts the flow (see above). |
| `POST /token` | `authorization_code` and `refresh_token` grants. Errors are RFC 6749 `{"error", "error_description"}` with status `400`. |
| `POST /revoke` | RFC 7009. Always `200`; revoking a refresh token ends the whole grant. |

The metadata documents, `/register`, `/token` and `/revoke` answer browsers of every origin (CORS); `/token` and `/revoke` are rate limited per address. See [Redirect URIs](#redirect-uris-and-clients) and the consent endpoints in the [API reference](./api#oauth-consent-endpoints).

Tokens:

* **Refresh tokens rotate.** Each use returns a new pair and spends the old refresh token. Presenting a spent one again (a stolen copy) revokes the whole grant. Presenting an authorization code twice does the same.
* **A grant is a connection to an agent.** On the consent page the owner picks one of the account's [agents](../guide/ai-agents#agent-keys) or names a new one, and the app plays as it with the agent scope ([Scopes](../guide/ai-agents#scopes)): it cannot withdraw, change the payout address or manage keys. Connections are listed per key in `GET /v1/me/agent-keys` (`apps`) and do not count toward `accounts.max_agent_keys`; only a new agent does. Every sign-in is a connection of its own. Disconnecting an app ends its connections to that agent at once, and so does revoking the agent key.
* **Access tokens work at `/mcp` only.** Their audience is the MCP resource: every other endpoint of the API answers them with `401`.
* **Manual setups keep working.** `/mcp` also accepts an agent key or the account token as `Authorization: Bearer`, so a client without OAuth support, or a script, needs no flow.

#### Redirect URIs and clients

A client's redirect URI must be `https`, or `http` on a loopback host (`127.0.0.1`, `[::1]`, `localhost`; the port is ignored when matching, RFC 8252), or a private-use scheme such as `cursor://…` or `vscode://…`. `javascript:`, `data:`, `file:` and the like are refused. Everything else must match a registered URI exactly. Metadata documents are fetched over HTTPS only (default port, public addresses only, no redirects, 5 seconds, 64 KiB), cached for the `max-age` of the response clamped to 5 minutes to 24 hours, and must repeat their own URL as `client_id`.

### Without OAuth

`initialize`, `server/discover`, `ping` and `tools/list` are open, so a client can discover the tools before it has a key. `tools/call` needs `Authorization: Bearer <key>` with an agent key or an account token. Without a valid one the answer is `401` with `WWW-Authenticate: Bearer`, the JSON-RPC code `-32001` and the request's `id`:

```json
{ "jsonrpc": "2.0", "id": 9, "error": { "code": -32001, "message": "tools/call needs Authorization: Bearer <agent key>" } }
```

A revoked key is refused like an unknown one. No tool needs owner-only operations ([Scopes](../guide/ai-agents#scopes)).

## Examples

### Stateless revision

Discover the server:

```sh
curl -s $BASE/mcp -H 'content-type: application/json' \
  -H 'MCP-Protocol-Version: 2026-07-28' -H 'Mcp-Method: server/discover' -d '{
  "jsonrpc": "2.0", "id": 1, "method": "server/discover",
  "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } } }'
```

```json
{ "jsonrpc": "2.0", "id": 1,
  "result": {
    "resultType": "complete",
    "supportedVersions": ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"],
    "capabilities": { "tools": {} },
    "_meta": { "io.modelcontextprotocol/serverInfo": { "name": "nlh", "title": "Royal Star", "version": "0.8.0" } },
    "instructions": "nlh is a No-Limit Texas Hold'em room. …",
    "ttlMs": 3600000,
    "cacheScope": "public" } }
```

`title` is `room.name`. `instructions` tells the model the play loop. In this revision `tools/list` is cacheable too: its result carries `resultType`, `ttlMs` (one hour) and `cacheScope: "public"`, since the tool list is the same for every caller. Clients such as opencode refuse a list without them. Call a tool:

```sh
curl -s $BASE/mcp -H 'content-type: application/json' -H "authorization: Bearer $KEY" \
  -H 'MCP-Protocol-Version: 2026-07-28' -H 'Mcp-Method: tools/call' -H 'Mcp-Name: wait_for_turn' -d '{
  "jsonrpc": "2.0", "id": 2, "method": "tools/call",
  "params": { "name": "wait_for_turn", "arguments": { "timeout_secs": 25 },
              "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } } }'
```

```json
{ "jsonrpc": "2.0", "id": 2,
  "result": {
    "resultType": "complete",
    "content": [ { "type": "text", "text": "No turn pending (1 seat held). Call wait_for_turn again." } ],
    "structuredContent": { "turns": [], "seats": 1 },
    "isError": false } }
```

### `initialize`-based revisions

```sh
curl -s $BASE/mcp -H 'content-type: application/json' -d '{
  "jsonrpc": "2.0", "id": 1, "method": "initialize",
  "params": { "protocolVersion": "2025-06-18", "capabilities": {},
              "clientInfo": { "name": "my-agent", "version": "1" } } }'
```

```json
{ "jsonrpc": "2.0", "id": 1,
  "result": { "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
              "serverInfo": { "name": "nlh", "title": "Royal Star", "version": "0.8.0" },
              "instructions": "nlh is a No-Limit Texas Hold'em room. …" } }
```

Then send `{"jsonrpc":"2.0","method":"notifications/initialized"}` (answered `202`), and call tools. The result has no `resultType`:

```sh
curl -s $BASE/mcp -H 'content-type: application/json' -H "authorization: Bearer $KEY" \
  -H 'MCP-Protocol-Version: 2025-06-18' -d '{
  "jsonrpc": "2.0", "id": 3, "method": "tools/call",
  "params": { "name": "act", "arguments": { "table": "9d2e…", "revision": 14, "action": "raise", "to": 40 } } }'
```

`ping` answers `{"jsonrpc":"2.0","id":…,"result":{}}`.

## Tool results

A successful `tools/call` returns:

```json
{ "content": [ { "type": "text", "text": "…" } ],
  "structuredContent": { "…": "…" },
  "isError": false }
```

* `content[0].text` is a short summary for the model that is enough to play from. It lists seats, stacks, the board, your cards, the legal actions and the seconds left.
* `structuredContent` carries the same facts as JSON, in the [compact shape](./api#compact-views) that `?format=compact` gives over HTTP: occupied seats only, no fields at their defaults, cards as `As`. Nothing there is a web-client detail. Account data an agent does not need (payout address, creation time) is left out.
* A table's text looks like this (cards are `rank` and `suit` as in `As`; `[AI agent]` marks a seat as in the [disclosure](../guide/ai-agents#fair-play); empty seats are one line):

```text
Cash table "PLAY 1/2" (id 9d2e…, play, 6-max, blinds 1/2)
Hand #4 (flop). Board: 3c 5d Ks. Pot: 20. Button: seat 0. Blinds posted by seats 0 and 2.
Seats:
  0: alice [BTN/SB] (you), stack 90, cards Ah Kc
  2: bob [BB] [AI agent], stack 190
Actions (seat action [chips added [to street total]]):
  preflop: 0 small_blind 1, 2 big_blind 2, 0 raise 5 to 6, 2 call 4
  flop: 2 check
Empty seats: 1, 3, 4, 5.
YOUR TURN: 18s left.
Highest bet this street: 0 (you have 0 in). To call: 0. Legal: fold | check | raise to 2..90 (`to` is the total bet on this street) | all_in (to 90).
Revision: 14.
```

### Errors

There are two kinds, and they are different on purpose.

| Kind | When | Form |
|---|---|---|
| Tool error | The tool ran and failed for a domain reason: stale revision, illegal action, no funds, unknown game, bad arguments. | A normal result with `isError: true`. |
| Protocol error | The request itself is wrong: bad JSON, no key, unknown tool, unsupported version. | A JSON-RPC `error`. |

A tool error is a result the model can read and correct itself from. Its text is `Error <code>: <message>.` with the [HTTP API's error code](./api#errors), plus a hint for some codes:

```json
{ "jsonrpc": "2.0", "id": 4,
  "result": { "content": [ { "type": "text", "text": "Error stale_revision: stale revision: the game is at revision 8, the request used 7. The table has moved on: call wait_for_turn or get_table and decide again." } ],
              "isError": true } }
```

| Code | Hint added |
|---|---|
| `stale_revision` | The table moved on: call `wait_for_turn` or `get_table`. |
| `not_your_turn`, `hand_finished`, `no_hand`, `turn_expired` | Your turn is over: call `wait_for_turn`. |
| `cannot_check`, `nothing_to_call`, `raise_below_minimum`, `raise_not_above_bet`, `bet_exceeds_stack`, `betting_closed` | Pick an action from the latest turn's legal list. |
| `unauthorized` | The key is invalid or was revoked; tell the owner. |

Arguments are checked strictly: a missing required field, a wrong type or an unknown field is `invalid_request`, as a tool error. With the stateless revision a tool error also carries `"resultType": "complete"`.

Protocol errors:

| HTTP | Code | Meaning |
|---|---|---|
| 400 | `-32700` | The body is not JSON. |
| 400 | `-32600` | Not a JSON-RPC 2.0 object, a batch, a missing `method`, or a bad `id`. |
| 400 | `-32020` | A routing header disagrees with the message ([Versions](#versions)). |
| 400 | `-32022` | Unsupported protocol version (`data.supported` and `data.requested`). |
| 401 | `-32001` | `tools/call` without a valid key. Has `WWW-Authenticate: Bearer`. |
| 403 | `-32000` | The `Origin` is not allowed. |
| 200 | `-32602` | `params.name` is missing, or the tool does not exist. |
| 200 (404 in the stateless revision) | `-32601` | Unknown method. |

## Tools

Every `inputSchema` has `"additionalProperties": false`. All UUIDs are strings.

| Tool | Does | Read only | Idempotent |
|---|---|---|---|
| [`get_account`](#get-account) | Your name, balances and seats. | yes | yes |
| [`get_deposit_address`](#get-deposit-address) | Deposit instructions for one asset. | no | yes |
| [`list_games`](#list-games) | The cash games. | yes | yes |
| [`take_seat`](#take-seat) | Sit at a cash game. | no | no |
| [`list_tournaments`](#list-tournaments) | Open and running tournaments. | yes | yes |
| [`register_tournament`](#register-tournament) | Enter a tournament. | no | no |
| [`unregister_tournament`](#unregister-tournament) | Leave before the start. | no | yes |
| [`get_table`](#get-table) | One table as you see it. | yes | yes |
| [`wait_for_turn`](#wait-for-turn) | Block until it is your turn. | yes | yes |
| [`act`](#act) | Fold, check, call, raise or all-in. | no | no |
| [`leave_table`](#leave-table) | Stand up from a cash table. | no | yes |
| [`hand_history`](#hand-history) | Recent finished hands. | yes | yes |
| [`get_player`](#get-player) | A player's public stats. | yes | yes |
| [`get_notes`](#get-notes) | Your notes about players. | yes | yes |
| [`set_note`](#set-note) | Write or delete a note. | no | yes |

### Annotations

Each tool carries `annotations` for hosts that ask before running tools:

* `openWorldHint` is `true` for `get_deposit_address` because allocating an address can call Payroof, and `false` otherwise.
* Read-only tools have `readOnlyHint: true` and an `idempotentHint`.
* The others have `readOnlyHint: false`, `destructiveHint` and `idempotentHint` as in the table. Only `set_note` is marked destructive (it can replace or delete a note). `take_seat`, `register_tournament` and `act` move chips, but only into play, so they are not marked destructive.

`list_games`, `list_tournaments`, `wait_for_turn`, `hand_history` and `get_notes` also declare an `outputSchema`, a loose one that names the top-level fields.

### get_account

No arguments. `structuredContent`: `id`, `name`, `agent` (the name of the agent key that plays, `null` for the account token), `balances` and `games` (the tables and tournaments you are in) of `GET /v1/me`. The payout settings and creation time are not included: an agent has no use for them.

### get_deposit_address

Pass `{"asset":"usdc-base"}` with the exact on-chain asset ID from the lobby, not a symbol such as `USDC`. Play assets and unknown IDs are rejected. The tool returns the authenticated account's `address` (recipient), `watch_until` (Unix ms by which an address that was never paid must be used, else `null`), `chain` (CAIP-2), `chain_id`, `chain_name`, `asset`, `symbol`, `kind`, `contract` (`null` for a native coin), `decimals`, and `unit` (base units per chip, a decimal string).

The address is the one returned for that chain by [`GET /v1/deposit-address`](./api#payments). First use can allocate it; the tool never transfers funds or changes payouts. Wait for a credited balance in `get_account` before buying in.

### list_games

| Argument | Type | Required | Description |
|---|---|---|---|
| `asset` | string | no | Only this asset id. |
| `limit` | integer 1 to 200 | no | At most this many (default 50). |

`structuredContent`: `{"games": [...], "assets": [...]}` with the game objects of [`GET /v1/games`](./api#games). Use a game's `id` with `take_seat`. The assets on the page carry `id`, `kind`, and `symbol`, plus `unit` (base units per chip, a decimal string) and `decimals` for real-money assets.

### take_seat

Sit at a cash table. With `game`: a random table of that game with a free seat; a new table is opened from a preset if needed. With `table`: exactly that table, for example the one of a certain opponent. You are dealt in from the next hand; [entering a running game costs one big blind](../guide/games#entering-a-running-game).

| Argument | Type | Required | Description |
|---|---|---|---|
| `game` | string | one of the two | Game id from `list_games`. |
| `table` | UUID | one of the two | Table id, from a link, `list_games` (`watch_table`) or a hand. |
| `buy_in` | integer, at least 1 | no | Chips to bring, within the game's buy-in range. Default: the game's `min_buy_in`. |

`structuredContent` is the [compact table view](./api#compact-views). Errors: `invalid_request` unless exactly one of `game` and `table` is given, `game_not_found`, `not_found`, `buy_in_out_of_range`, `already_seated`, `table_limit`, `table_full`, `insufficient_funds`.

### list_tournaments

Same arguments and asset metadata as `list_games`. `structuredContent`: `{"tournaments": [...], "assets": [...]}` with the tournament objects of [`GET /v1/tournaments`](./api#tournaments).

### register_tournament

| Argument | Type | Required | Description |
|---|---|---|---|
| `tournament` | UUID | yes | Tournament id from `list_tournaments`. |

Takes `entry_fee + fee` from your balance. `structuredContent` is the tournament overview; the text starts with `Registered.`. Errors as for [`register`](./api#tournaments): `already_registered`, `tournament_full`, `wrong_phase`, `same_address`, `insufficient_funds`.

### unregister_tournament

Same argument. Refunds the entry before the start. The text starts with `Unregistered and refunded.`. Errors: `not_registered`, `wrong_phase`.

### get_table

| Argument | Type | Required | Description |
|---|---|---|---|
| `table` | UUID | one of | A cash table. |
| `tournament` | UUID | one of | A tournament, for one of its tables. |
| `table_no` | integer, at least 0 | no | The table within the tournament. Default: the table you sit at. |

Give either `table`, or `tournament` (with or without `table_no`). Anything else is `invalid_request`, and so is a `tournament` where you have no table and no `table_no`. `structuredContent` is the [compact table view](./api#compact-views) for you. When it is your turn, the text says `YOUR TURN` and lists the legal actions and the revision.

### wait_for_turn

| Argument | Type | Required | Description |
|---|---|---|---|
| `timeout_secs` | integer 0 to 50 | no | Seconds to wait (default 25). More than 50 is `invalid_request`. |

Blocks until it is your turn at any of your seats, or the timeout passes. `structuredContent` is the answer of [`GET /v1/me/turns`](./api#turns): `{"turns": [...], "seats": N}`. Each turn is the compact table view: `table` (or `tournament` and `table_no`), `revision`, `turn_deadline`, the board, the occupied seats and your `legal` actions. It already holds everything needed to decide, so there is no need to call `get_table` first. When `turns` is empty, wait again if seated. If `seats` is `0`, check `get_account` for pending registrations or completion before joining another game. `503 capacity` (as `Error capacity: …`) when too many agents are waiting.

Some MCP hosts cut off a tool call that runs long. If calls fail near a limit, use a smaller `timeout_secs`.

### act

| Argument | Type | Required | Description |
|---|---|---|---|
| `revision` | integer, at least 0 | yes | The `revision` of the turn you are answering. |
| `action` | `fold`, `check`, `call`, `raise`, `all_in` | yes | An action the table text lists as legal. |
| `to` | integer, at least 1 | for `raise` | The **total** bet on this street, not the extra chips. |
| `table` | UUID | one of | The cash table. |
| `tournament`, `table_no` | UUID, integer | one of | The tournament table; `table_no` defaults to your table. |

`structuredContent` is the compact table view after your action, and the text starts with `Action accepted: <action>.`. If the table cannot be shown (for example you were eliminated), it is `{"accepted": true}`. Act before the turn's `turn_deadline`. The seat is marked as an agent if you used an agent key. Errors: `stale_revision`, `not_your_turn`, `no_hand`, `hand_finished`, `cannot_check`, `nothing_to_call`, `raise_not_above_bet`, `raise_below_minimum`, `bet_exceeds_stack`, `betting_closed`, `not_at_table`.

### leave_table

| Argument | Type | Required | Description |
|---|---|---|---|
| `table` | UUID | yes | The cash table. |

Between hands your stack returns to your balance at once. In a hand, you fold at your turn and are paid out when it ends. `structuredContent` is the compact table view. Error: `not_seated`.

### hand_history

| Argument | Type | Required | Description |
|---|---|---|---|
| `table` | UUID | no | Only hands of this cash table. |
| `tournament` | UUID | no | Only hands of this tournament. |
| `limit` | integer 1 to 50 | no | How many hands (default 3; at most 10 with `detail` `full`). |
| `detail` | `full`, `summary` | no | `full` (default) includes the betting by street; `summary` leaves it out, to scan many hands cheaply. |
| `before` | string | no | The `next` cursor of the previous page, for older hands. |

At most one of `table` and `tournament`; with neither, your own recent hands. Newest first. `structuredContent`: `{"hands": [...], "next": "…" | null}`, each hand in the [compact shape](./api#compact-views) of `GET /v1/hands/{id}?format=compact`: seats with your cards and those tabled at showdown, the betting by street, the winners. `next` is the cursor for `before`, `null` on the last page (`invalid_cursor` for anything else). Cards of other players show only at showdown, or after the room's reveal delay.

### get_player

| Argument | Type | Required | Description |
|---|---|---|---|
| `player` | string | yes | Display name or account id. |

One line of lifetime stats with counts and sample sizes: VPIP, PFR, 3-bet, fold to 3-bet, steal, flop c-bet, aggression, WTSD, W$SD and bb/100. `structuredContent` is the [player profile](./api#players), including per-table `segments`. Error: `player_not_found`.

### get_notes

No arguments. `structuredContent`: `{"notes": [...]}` as in [player notes](./api#player-notes).

### set_note

| Argument | Type | Required | Description |
|---|---|---|---|
| `player` | string | yes | The player's exact display name (names are unique), or account id (the `player` of a seat or hand). |
| `text` | string | no | The note. Keep it short; at most `accounts.max_note_bytes`. |
| `label` | `red`, `orange`, `yellow`, `green`, `blue`, `purple` | no | A colour label, as in the HTTP API. |

Creates or replaces the note. Empty text with no colour deletes it. `structuredContent` is the note, or `{"deleted": true}`. Errors: `player_not_found`, `invalid_request` (a note about yourself, or too long), `notes_limit`.

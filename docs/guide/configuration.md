# Configuration

nlh reads one TOML file. Every key has a default, unknown keys are rejected (also inside `[[assets]]` and `[[lobby.*]]`), and validation reports **every** problem together with the offending key, for example `assets[1].unit: must be a positive integer`.

The repository ships [`nlh.example.toml`](https://github.com/NLH-rs/NLH/blob/main/nlh.example.toml), a complete file with every key at its default, plus a realistic multi-chain setup you can trim: Ethereum, Base, Polygon, Arbitrum One and BNB Smart Chain with their native coins (ETH, POL, BNB), USDC and USDT, and a lobby of cash games and tournaments on every network (the `[[chains]]`, `[[assets]]` and lobby entries are examples to adapt; the tests parse and validate the file). With no file at all, nlh runs with built-in defaults: one `play` asset, no chain, and one lobby preset, `Play 6-max 5/10` (see [Lobby](#lobby-presets-and-the-starter-table)).

## Command line

```text
nlh [--config FILE] [serve]
nlh [--config FILE] check-config
nlh healthcheck [URL]
```

| Command | Meaning |
|---|---|
| `nlh` / `nlh serve` | Run the server (the default). |
| `nlh check-config` | Load the config **and** the secrets from the environment, validate both, print a summary and exit. Exit code 0 when valid, 1 otherwise. |
| `nlh healthcheck [URL]` | Plain-HTTP probe, exit 0 only on a `200` answer. The default URL probes the address the server is bound to: the IP of `NLH_BIND` and its port, except that a wildcard bind (`0.0.0.0`, `[::]`) is probed through `127.0.0.1`. If `NLH_BIND` is unset or does not parse, it is `http://127.0.0.1:8080/healthz` (a port number in an unparsable value is still used). This is the container `HEALTHCHECK`; the image has no `curl`. |
| `--config FILE`, `-c FILE` | Config path; global flag, valid before or after the subcommand. |
| `--help`, `--version` | As usual. |

`check-config` prints a line such as:

```text
configuration OK: 3 asset(s), 2 cash preset(s), 1 tournament template(s), payout worker on, admin API off
```

The config file is the first that applies of: `--config FILE`, `$NLH_CONFIG`, `./nlh.toml` if it exists, otherwise the built-in defaults.

## Environment

| Variable | Meaning |
|---|---|
| `NLH_CONFIG` | Config path (used when `--config` is absent). |
| `NLH_BIND` | Overrides `server.bind`. The image sets it to `0.0.0.0:8080`. |
| `NLH_VOICE_PUBLIC_ADDR` | Overrides `voice.public_addr` and turns voice on (see [`[voice]`](#voice)). |
| `RUST_LOG` | Log filter, default `info` (for example `RUST_LOG=nlh=debug`). |

Apart from the secrets below, these two `NLH_*` variables are the only settings the environment overrides; everything else lives in the file.

## Secrets

Secrets are never read from the TOML file. Each one comes from the variable `NAME`, or from the file named by `NAME_FILE` (Docker and Kubernetes secrets). Set one of the two, not both: that is an error. Surrounding whitespace is trimmed and an empty value is an error. Secrets are validated at startup and never logged.

| Variable | Required | Format and purpose |
|---|---|---|
| `NLH_ADMIN_TOKEN` | no | At least 32 bytes (e.g. `openssl rand -hex 32`). Enables `/v1/admin/*`; without it those routes answer `404 admin_disabled`. |
| `NLH_PAYROOF_TOKEN` | with an on-chain asset | Payroof API bearer token (needs the `references` permission). |
| `NLH_PAYROOF_WEBHOOK_SECRET` | with an on-chain asset | `whsec_` followed by base64url of exactly 32 bytes. |
| `NLH_PAYOUT_PRIVATE_KEY` | no | Hot wallet key, `0x` + 64 hex digits, used on every chain. Without it (or without `[[chains]]`, or with `payout.enabled = false`) the payout workers are off: withdrawals are accepted and held `pending`, but nothing is paid. |
| `NLH_ALTCHA_HMAC_KEY` | no | At least 32 bytes of any string (for example `openssl rand -hex 32`). Signs the proof-of-work challenges of [`[altcha]`](#altcha). Without it each process generates a random key at start-up. Set it when several instances serve one site (a challenge issued by one must verify on another) and to keep challenges valid across a restart; a key shorter than 32 bytes is refused. |

```sh
docker run … -e NLH_PAYROOF_TOKEN_FILE=/run/secrets/payroof_token …
```

## `[server]`

| Key | Default | Description |
|---|---|---|
| `bind` | `"127.0.0.1:8080"` | Listen address; must be a socket address (IP literal and port, no hostnames). Overridden by `NLH_BIND`. |
| `request_timeout_secs` | `15` | Per-request timeout (`408 timeout`); also the grace period for draining requests on shutdown. Must be greater than 0. |
| `max_body_bytes` | `65536` | Maximum request body (`413 payload_too_large`). Must be greater than 0. |
| `max_inflight` | `512` | Maximum concurrently handled requests; beyond it `503 overloaded`. Must be greater than 0. |
| `max_tcp_connections` | `4096` | Socket budget including keep-alive, WebSockets and long polls. Leave file descriptor headroom. Excess connections wait in the OS backlog; set header timeouts and per-client limits at your TLS proxy too. |
| `max_turn_waiters` | `2048` | Maximum clients waiting for a turn at once (`GET /v1/me/turns?wait=` and the MCP tool `wait_for_turn`); beyond it `503 capacity` with `retry-after: 1`. A waiter gives its `max_inflight` slot back while it sleeps, so waiters never crowd out other requests; each costs roughly 10 to 20 KB (connection buffers and a task), so the default fits a 128 MB container. Every waiter is also an open socket: raise the process's file-descriptor limit (`ulimit -n`) above this number plus `max_inflight`. Must be greater than 0. |
| `max_tcp_connections_per_ip` | `256` | Sockets one client address may hold open (keep-alive and WebSockets included); further connections are closed at once. Peers in `trusted_proxies` are exempt. Must be greater than 0. |
| `requests_per_minute` | `6000` | Request budget per client IP per minute (`429 rate_limited`). Must be greater than 0. |
| `signups_per_minute` | `10` | Account creation (`POST /v1/accounts`, `POST /register`) budget per client IP per minute. Must be greater than 0. |
| `signups_per_hour` | `30` | The same per hour, which stops slow mass registration from one machine. Must be greater than 0. |
| `expensive_per_minute` | `60` | Budget per client IP per minute for requests that allocate server resources: creating tables, tournaments and agent keys, WebSocket tickets, withdrawals, voice sessions, and seating, rebuying and registering for tournaments (`/v1/tables/seat`, `join`, `rebuy`, `register`). Must be greater than 0. |
| `share_enabled` | `true` | Enable public benchmark images, hand exports and social metadata. The regular web views and `/v1` API still work when disabled. |
| `share_per_minute` | `30` | Public share requests per client IP per minute. Must be greater than 0. |
| `max_share_jobs` | `2` | Concurrent share jobs. Additional requests get `503` with `Retry-After`. Set between 1 and 32. |
| `auth_failures_per_minute` | `30` | Requests per client IP and minute that were answered `401`. Beyond it, requests that carry an `Authorization` header get `429` before any database lookup; anonymous requests are not affected. Must be greater than 0. |
| `log_format` | `"text"` | `"text"` or `"json"`. |
| `trusted_proxies` | `[]` | Reverse proxies, as IP addresses or CIDR blocks (`"172.30.53.2/32"`, `"10.0.0.0/8"`), whose `X-Forwarded-For` header names the client for rate limits. Empty: the TCP peer is the client. |
| `cors_origins` | the official clients | Browser origins allowed to call the API cross-origin. The default is `["https://nlh-rs.github.io", "tauri://localhost", "http://tauri.localhost"]`, so any room opens in the official browser and desktop clients. Use exact `scheme://host[:port]`, no path. `["*"]` allows any origin; that is safe because tokens travel in the `Authorization` header, never in cookies. `[]` disables CORS, which suits a front end served only from the same origin. |
| `public_url` | unset | The origin clients reach this server at, such as `"https://api.example.com"` (no path, no trailing slash). `GET /llms.txt` and `GET /skill.md` use it for absolute links and to fill in the server address; `GET /prompt`, `/{amount}-{SYMBOL}` and `/doordie.md` need it; `POST /mcp` also accepts browser requests from it. Unset: those documents link relatively. It is also the OAuth issuer (see [`[oauth]`](#oauth)). |
| `web_url` | unset | The origin of the web client, such as `"https://play.example.com"` (no path or trailing slash). The server uses it for consent and signup links. Needed for [`[oauth]`](#oauth). |
| `web_routing` | `"path"` | Browser link routing: `"path"` for `/authorize`; `"hash"` for standalone clients with `/#/authorize`. |

The limit tables are bounded in memory (at most 16384 addresses per window): when an address-spraying flood fills one, plain requests still pass while sign-ups and the other limited requests are refused until the window ends. The limits are per client address (IPv6 per /64): the TCP peer, or, for requests from a `trusted_proxies` peer, the right-most `X-Forwarded-For` entry that is not a trusted proxy; see [Deployment](./deployment#reverse-proxy-and-tls). `GET /healthz` is exempt from all limits.

## `[database]`

| Key | Default | Description |
|---|---|---|
| `path` | `"nlh.sqlite"` | SQLite file (WAL, `synchronous=FULL`, foreign keys on). Relative paths are relative to the working directory, which is `/data` in the image. Must not be empty. |
| `busy_timeout_ms` | `5000` | SQLite busy timeout. Must be greater than 0. |

## `[accounts]`

| Key | Default | Description |
|---|---|---|
| `max_accounts` | `100000` | Sign-up cap (`503 capacity` beyond it). Must be greater than 0. |
| `max_name_bytes` | `32` | Maximum display name length in bytes, `1..=256`. Names are unique case-insensitively (compared trimmed, lowercased, with inner whitespace collapsed); a taken name is `409 name_taken`. |
| `max_notes` | `5000` | Most [player notes](../reference/api#player-notes) one account may keep (`409 notes_limit` beyond it). Must be greater than 0. |
| `max_note_bytes` | `2000` | Longest player note in bytes, `1..=65536`. |
| `max_agent_keys` | `5` | Most [agent keys](./ai-agents#agent-keys) one account may hold (`409 agent_keys_limit` beyond it). Must be greater than 0. |

## `[games]`

| Key | Default | Description |
|---|---|---|
| `max_tables` | `1000` | User-created plus lobby cash tables. |
| `max_tournaments` | `200` | Tournaments that are registering or running. |
| `turn_timeout_secs` | `30` | Time to act before the server checks (if legal) or folds. |
| `hand_delay_ms` | `1500` | Pause between hands at cash tables and at each tournament table when the finished hand had no showdown (everybody else folded). The finished hand stays visible for this long. |
| `showdown_delay_ms` | `5000` | The same pause after a hand that went to a showdown, long enough to read who won with which hand and to see the opponents' cards. Must not be less than `hand_delay_ms`. |
| `showdown_pot_delay_ms` | `1000` | Added to `showdown_delay_ms` for every awarded pot beyond the first (side pots take longer to read). `0` disables it. |
| `max_missed_turns` | `2` | Consecutive timeouts before a cash seat is removed after the hand. Tournaments never remove players. |
| `tick_ms` | `250` | Background driver period. |
| `idle_table_secs` | `600` | Empty user-created tables, and surplus empty lobby tables, are removed after this long. |
| `finished_retention_secs` | `3600` | Finished or cancelled tournaments stay visible this long, then are closed. |
| `max_games_per_account` | `5` | Tables plus active tournaments one account may own at a time. |

`max_tables`, `max_tournaments`, `turn_timeout_secs`, `max_missed_turns`, `tick_ms`, `idle_table_secs`, `finished_retention_secs` and `max_games_per_account` must be greater than 0. The two delays may be `0`; `showdown_delay_ms` must not be shorter than `hand_delay_ms`.

## `[referrals]`

Rewards for inviting players; the mechanics and the revenue split are in [Revenue](./revenue#player-invitations).

| Key | Default | Description |
|---|---|---|
| `inviter_bps` | `500` | Share of real-money rake and fees paid to the account that invited a player, in basis points. |
| `friend_bps` | `1000` | Share returned to the invited player. |

Both are shares of real-money game revenue only. Set both to `0` to stop rewards; their sum may not exceed `10000`. `GET /v1/room` reports them as `invitations`.

## `[fair_play]`

Server-side measures against collusion and abuse; see [Fair play](./games#fair-play) for what they mean for players.

| Key | Default | Description |
|---|---|---|
| `max_cash_tables` | `4` | Most cash tables one account may be seated at concurrently (`409 table_limit` beyond it). A seat marked leaving still counts until it is removed. Must be at least 1. |
| `rathole_secs` | `3600` | Anti-ratholing window in seconds; `0` disables it. After an account cashes out of a cash game (a lobby preset, or a user-created table), rejoining that same game within this time needs a buy-in of at least the chips it left with. The allowed range becomes `max(min_buy_in, left) ..= max(max_buy_in, left)`; outside it the join fails with `422 buy_in_out_of_range`. The memory of cash-outs is kept in RAM only and is forgotten when the server restarts. |
| `one_address_per_table` | `false` | When `true`, two accounts whose requests come from the same client address cannot sit at the same cash table at once, nor register for the same tournament (`409 same_address`); quick seating simply skips such tables. The client address is the one used for rate limits (see `server.trusted_proxies`; IPv6 per /64). Seat addresses are kept in RAM only, so after a restart earlier seats do not conflict. |

`one_address_per_table` is off by default because many honest players share an address (home or office NAT, carrier-grade NAT, university networks, VPN exits); turn it on when collusion between accounts is a bigger risk than excluding those players. It only works when the server sees real client addresses: behind a reverse proxy, list the proxy in `server.trusted_proxies`, otherwise every player appears to come from the proxy.

## `[rake]`

House revenue from cash games; see [Revenue](./revenue#cash-game-rake) for the exact math. Tournaments take no rake.

| Key | Default | Description |
|---|---|---|
| `bps` | `500` | Share of the pot in basis points (500 = 5%). `0` disables the rake; at most `10000`. |
| `cap_big_blinds` | `3` | Most chips taken from one hand, in big blinds (the cap is this times the table's big blind). `0` means no cap. `cap_big_blinds * big_blind` must fit `i64`. |
| `no_flop_no_drop` | `true` | Hands that end before the flop is dealt are not raked. |

These values apply to every table created through `POST /v1/tables` (clients cannot change them) and to lobby presets that do not override them with `rake_bps` / `rake_cap_big_blinds`.

## `[tournaments]`

| Key | Default | Description |
|---|---|---|
| `fee_bps` | `1000` | House fee of tournaments created through the API: `fee = floor(entry_fee * fee_bps / 10000)`, charged on top of the entry fee ("100+10" for 10%). At most `10000`. Lobby templates ignore it and set their own `fee`. |
| `inactivity_timeout_secs` | `900` | Seconds without an accepted player action before a running tournament stops dealing, lets live hands finish and splits the remaining prizes (extended if needed to cover the delay between hands plus one turn). See [When nobody acts](./games#when-nobody-acts). Must be greater than 0. |

## `[websocket]`

Push updates over `GET /v1/ws`; see the [WebSocket reference](../reference/websocket). All numbers must be greater than 0.

| Key | Default | Description |
|---|---|---|
| `enabled` | `true` | `false` removes `GET /v1/ws` and `POST /v1/ws/ticket`. |
| `max_connections` | `1000` | Simultaneous connections; further upgrades get `503 capacity`. It also caps the number of unredeemed tickets. |
| `max_subscriptions` | `32` | Topics per connection (`too_many_subscriptions`). |
| `ping_interval_secs` | `20` | Seconds between server pings. Any client frame counts as a sign of life. |
| `max_missed_pongs` | `2` | Pings that may go unanswered; the next silent interval closes the connection with `4000`. A client that cannot take a write within `ping_interval_secs * (max_missed_pongs + 1)` is closed with `4001`. |
| `ticket_ttl_secs` | `30` | A ticket from `POST /v1/ws/ticket` is single-use and valid this long. |
| `max_message_bytes` | `4096` | Largest client frame; bigger ones close the connection with `1009`. |
| `max_connections_per_ip` | `32` | Connections one client address (IPv6 per /64) may hold; more get `429 rate_limited`. Behind a proxy, set `server.trusted_proxies` so clients are told apart. |
| `max_tickets_per_account` | `8` | Unredeemed tickets one account may hold (`429 rate_limited` beyond). |
| `lobby_min_interval_ms` | `500` | Fewest milliseconds between two `lobby` updates on one connection. The lobby changes with every action at every table, so updates are spaced (the latest state is always sent, never a stale one); `0` sends every change. |
| `max_ops_per_minute` | `120` | Client operations (subscribe, unsubscribe, ping) per connection per minute; the next operation gets a `rate_limited` error and the server closes the connection with `1008`. |

The upgrade request itself counts against the per-address `server.requests_per_minute` budget like any other request; after it, only `max_ops_per_minute` limits the frames of a connection.

## `[voice]`

Table voice and video chat through a built-in WebRTC relay; see [Voice and video chat](./voice). It turns on as soon as `public_addr` is set (or the environment variable `NLH_VOICE_PUBLIC_ADDR`, which overrides it), unless `enabled = false`. Without an address it stays off, because browsers would have nowhere to send media. The keys are only checked while voice is on.

| Key | Default | Description |
|---|---|---|
| `enabled` | unset | Unset: on when `public_addr` is set. `false`: off even with an address. `true`: on, and a missing `public_addr` is a configuration error. When on, the server adds `POST /v1/tables/{id}/voice` and `POST /v1/tournaments/{id}/tables/{table}/voice`, opens the UDP socket and sets `voice.enabled` in `GET /v1/room`. |
| `udp_bind` | `"0.0.0.0:3478"` | The local UDP socket for all media; an IP literal and a port. |
| `tcp` | `true` | Also listen for ICE-TCP on the same address and port, the fallback for networks that block UDP. Publish and open the TCP port too. |
| `public_addr` | unset | **Turns voice on.** `IP:port` that browsers send media to: the server's public IP and the published UDP port (not a container address, not a host name, not `0.0.0.0`, not port 0). `NLH_VOICE_PUBLIC_ADDR` overrides it. |
| `real_money` | `false` | Allow voice at tables whose asset is not play chips. Off, because talking enables collusion (`403 voice_not_allowed`). |
| `max_peers` | `100` | Simultaneous connections across all rooms, `1..=5000` (`503 voice_full` beyond it). Every video stream is relayed to up to eight other players, so size it for the CPU and uplink of the host. |
| `max_video_kbps` | `400` | Ceiling for the video each browser sends (`b=AS` in the SDP answer), `0..=8000`; `0` leaves it to the browser. The relay's upstream is at most peers x 8 x this. |

## `[oauth]`

OAuth 2.1 for MCP clients: Claude, Claude Code, VS Code, Cursor and others connect with the URL `{public_url}/mcp` alone and the person approves in the browser; see [AI agents](./ai-agents#mcp-no-shell-needed) and the [MCP reference](../reference/mcp#authentication). The server is its own authorization server (the issuer is `server.public_url`), and the consent page is part of the web client at `server.web_url`. It turns on as soon as both are set, unless `enabled = false`. Without it, `POST /mcp` accepts agent keys and account tokens only and its discovery stays open. The issuer should be an `https` URL; MCP clients refuse anything else except for local development.

| Key | Default | Description |
|---|---|---|
| `enabled` | unset | Unset: on when `server.public_url` and `server.web_url` are both set. `false`: off even then. `true`: on, and a missing URL is a configuration error. When off the OAuth routes are not registered (plain `404`). |
| `access_token_secs` | `3600` | Lifetime of an access token, `1..=86400`. |
| `refresh_token_days` | `90` | Lifetime of a refresh token, renewed with every use, `1..=3650`. An app unused for this long is approved again. |
| `request_secs` | `600` | How long a pending authorization request and an authorization code stay valid, `1..=86400`. |
| `max_clients` | `10000` | Dynamically registered clients kept. Beyond it the oldest never-approved registrations are dropped; if every one was approved, registering answers `503`. |
| `registration` | `true` | Offer `POST /register` (RFC 7591), which Cursor and older clients need. Clients that publish a metadata document at their `client_id` URL need no registration. Registration is limited per address by `server.signups_per_minute`; `POST /token` and `POST /revoke` by a tenth of `server.requests_per_minute`. |

## `[altcha]`

A proof of work ([Altcha](https://altcha.org) v1) in front of the endpoints that create load: `POST /v1/accounts`, `POST /v1/tables` and `POST /v1/tournaments` need an `Altcha` header holding a solved challenge from `GET /v1/altcha` (see the [API](../reference/api#proof-of-work)). It complements `server.signups_per_minute`, which still applies: the rate limit answers first, then the proof is checked, and checking one costs the server a SHA-256 and an HMAC while solving it costs the client up to `max_number` hashes. Challenges are signed with `NLH_ALTCHA_HMAC_KEY` (see [Secrets](#secrets)).

| Key | Default | Description |
|---|---|---|
| `enabled` | `true` | `false` removes `GET /v1/altcha` (404) and the requirement. |
| `max_number` | `100000` | The secret number of a challenge is uniform in `0..=max_number`; a client needs about half that many hashes (a fraction of a second in a browser). `1000..=10000000`. |
| `expires_secs` | `300` | A challenge is valid this long and works once. `10..=86400`. |
| `escalate_after` | `10` | Challenges one client address may fetch per `escalation_window_secs` at the base difficulty; every further block of this many doubles `max_number` for that address (so a sign-up or table-creation loop pays more and more, while a person never notices). `0` turns it off. |
| `max_escalation` | `6` | Most doublings, `0..=16`; the result never exceeds `10000000`. |
| `escalation_window_secs` | `3600` | Window in which challenges per address are counted. Must be greater than 0. |
| `max_pending` | `100000` | Solved challenges remembered to refuse replays (about 100 bytes each, dropped when they expire). When that many unexpired ones are held, the protected endpoints answer `503 busy` instead of growing the set. `1..=1000000`. |

The replay memory is per process and in RAM: behind several instances a solved challenge could be replayed once per instance within `expires_secs`, so keep the budgets (`signups_per_minute`, `max_games_per_account`) in place.

## `[history]`

Who may see the hole cards of finished hands (`GET /v1/hands`); see [Hand history](./games#hand-history-and-replays) for the reasoning.

| Key | Default | Description |
|---|---|---|
| `reveal_after_secs` | `86400` | Seconds after a cash hand ended, or after its tournament finished for a tournament hand, before every dealt-in seat's cards become public. At least `60`. |
| `reveal_hole_cards` | `true` | `false` never reveals folded or mucked cards to anyone but their owner; only cards tabled at showdown are public. |

## `[[chains]]`

One entry per EVM chain; at least one is required (with `[payroof]`) when any `native` or `erc20` asset is configured. Every on-chain asset names its chain with `chain = <id>`. Missing keys take the defaults below, so set `id` and `rpc_url` explicitly.

| Key | Default | Description |
|---|---|---|
| `id` | `31337` | EIP-155 chain id, unique. Payroof asset ids are `eip155:<id>/…`. |
| `name` | `"eip155:<id>"` | Display name shown by `/v1/assets` and `/v1/deposit-address`; 1 to 32 printable characters. |
| `rpc_url` | `"http://127.0.0.1:8545"` | JSON-RPC endpoint (`http://` or `https://`) used by the chain's payout worker, `/readyz` and the admin treasury report. |
| `confirmations` | `2` | Blocks, counting the one that contains the transaction, before a payout is final. Must be greater than 0. |
| `rpc_timeout_secs` | `10` | Timeout of RPC calls. Must be greater than 0. |
| `max_fee_per_gas_gwei` | `[payout]`'s | Payout fee cap on this chain. Gwei with up to 9 decimals (`0.5`, `"0.001"`). Must be greater than 0. |
| `priority_fee_gwei` | `[payout]`'s | Payout priority fee on this chain; must not exceed the chain's fee cap. L2s such as Base or Arbitrum need only a fraction of a gwei; Polygon needs at least about 25 to 30 gwei, BNB Smart Chain about 0.05. |
| `explorer_url` | none | Optional block explorer origin, `https://` with no path or trailing slash (`https://etherscan.io`). `GET /v1/assets` returns it on every on-chain asset of the chain as `explorer_url` so clients can link `<explorer_url>/tx/<hash>`. |

```toml
[[chains]]
id = 8453
name = "Base"
rpc_url = "https://mainnet.base.org"
confirmations = 10
max_fee_per_gas_gwei = 0.5
priority_fee_gwei = 0.001

[[chains]]
id = 42161
name = "Arbitrum One"
rpc_url = "https://arb1.arbitrum.io/rpc"
confirmations = 10
max_fee_per_gas_gwei = 0.5
priority_fee_gwei = 0

[[chains]]
id = 137
name = "Polygon"
rpc_url = "https://polygon.drpc.org"
explorer_url = "https://polygonscan.com"
confirmations = 64
max_fee_per_gas_gwei = 500
priority_fee_gwei = 30       # Polygon does not mine lower tips

[[chains]]
id = 56
name = "BNB Smart Chain"
rpc_url = "https://bsc-rpc.publicnode.com"
explorer_url = "https://bscscan.com"
confirmations = 15
max_fee_per_gas_gwei = 3
priority_fee_gwei = 0.05
```

`nlh.example.toml` in the repository is a complete example with five chains, native coins, USDC and USDT, and a lobby of cash games and tournaments on every network.

## `[payroof]`

Required when any `native` or `erc20` asset is configured.

| Key | Default | Description |
|---|---|---|
| `origin` | none, required | Origin of your Payroof server, `http(s)://`, **no trailing slash**. |
| `timeout_secs` | `10` | Timeout of Payroof calls. Must be greater than 0. |
| `webhook_tolerance_secs` | `300` | Allowed difference in seconds between now and the `payroof-timestamp` header. Must be greater than 0. |

## `[payout]`

The hot wallet workers, one per `[[chains]]` entry, all signing with the same key. They run only when `enabled` is true, a chain is configured and `NLH_PAYOUT_PRIVATE_KEY` is set.

| Key | Default | Description |
|---|---|---|
| `enabled` | `true` | Run the worker (when a key is present). |
| `poll_interval_ms` | `2000` | Worker loop period. Must be greater than 0. |
| `max_fee_per_gas_gwei` | `500` | Fee cap of chains without their own; withdrawals wait while the network is pricier. Gwei with up to 9 decimals. Must be greater than 0. |
| `priority_fee_gwei` | `1` | EIP-1559 tip of chains without their own (up to 9 decimals); must not exceed `max_fee_per_gas_gwei`. |
| `native_gas_limit` | `21000` | Smallest gas limit of native transfers; at least 21000. When the node's `eth_estimateGas` plus 25% is higher (Arbitrum charges L1 data as gas), that is used. |
| `erc20_gas_limit` | `100000` | Smallest gas limit of token transfers (see `native_gas_limit`); at least 21000. |
| `max_pending` | `16` | Signed-or-broadcast but unconfirmed transactions per chain at once. Must be greater than 0. |

## `[withdrawals]`

Safeguards between a deposit and its withdrawal, for on-chain assets (see [Payments](./payments#withdrawal-safeguards)). All keys are optional.

| Key | Default | Description |
|---|---|---|
| `playthrough_bps` | `10000` | Share of the deposited chips an account must put into real-money pots (cash hands and tournament entries) before they can be withdrawn, in basis points: `10000` means the deposits must be played through once, `5000` half of them, `0` turns the lock off. At most `10000`. Winnings above the deposits are withdrawable at once. |
| `delay_secs` | `600` | A new withdrawal stays `pending` and cancellable at least this long before the payout worker takes it. `0` pays out as soon as the worker runs. At most `2592000` (30 days). |
| `new_address_delay_secs` | `86400` | The first withdrawal to an address, or saving it as the payout address, starts this clock for the account. Withdrawals to the address wait until it ran out, and never less than `delay_secs`. `0` disables the extra wait. At most `2592000`. |

## `[[assets]]`

Zero entries mean one built-in asset, `{ id = "play", kind = "play", symbol = "PLAY", starting_balance = 10000 }`. Once you write any `[[assets]]`, that list replaces the built-in one entirely (include a `play` entry if you want one). At least one asset is required.

| Key | Applies to | Default | Description |
|---|---|---|---|
| `id` | all | required | `[a-z0-9-]{1,16}`, unique. Used in every API path and body. |
| `kind` | all | required | `"play"` (virtual chips), `"native"` (the chain coin, Payroof `eip155:<chain>/slip44:<slip44>`; at most one per chain) or `"erc20"`. |
| `chain` | `native`, `erc20` | required | The `[[chains]]` id the asset lives on. Balances are per asset, so the same token on two chains is two assets (`usdc-base`, `usdc-arb`). Rejected for `play`. |
| `symbol` | all | required | Display symbol, 1 to 12 printable characters. |
| `starting_balance` | `play` | `0` | Chips credited once at account creation; at most `i64::MAX`. Rejected for on-chain kinds. |
| `decimals` | `native`, `erc20` | required | Token decimals, at most 36. Informational for clients. Rejected for `play`. |
| `unit` | `native`, `erc20` | required | Base units per chip, a positive integer (TOML integer or decimal string, up to 128 bits). `max_withdrawal * unit` must fit in 128 bits. Rejected for `play`. |
| `slip44` | `native` | `60` | SLIP-44 coin type of the coin, the last part of its Payroof asset id: `60` for ETH (also on Base and Arbitrum), `966` for POL on Polygon (`eip155:137/slip44:966`), `714` for BNB on BNB Smart Chain (`eip155:56/slip44:714`). Rejected for `erc20` and `play`. |
| `contract` | `erc20` | required | Token address, lowercase or valid EIP-55; stored lowercase; unique among the assets of a chain. Rejected for `native` and `play`. |
| `min_withdrawal` | `native`, `erc20` | `1` | Smallest withdrawal in chips; at least 1 and at most `max_withdrawal`. |
| `max_withdrawal` | `native`, `erc20` | `i64::MAX / 4` | Largest withdrawal in chips. |
| `withdrawal_fee` | `native`, `erc20` | `0` | Chips the house keeps per withdrawal, charged on top of the amount and booked as [revenue](./revenue#withdrawal-fees) when the withdrawal is confirmed (refunded if it fails or is cancelled). `max_withdrawal + withdrawal_fee` must not exceed `i64::MAX`. |

With `unit = "1000000000000"` (1e12 wei) one ETH chip is 0.000001 ETH. See [Payments](./payments#units-chips-and-dust).

## `[prices]`

Optional display-only quotes for `GET /v1/assets`. No feeds are enabled by default.
Use the configured on-chain **asset ID**, not its symbol. For example:

```toml
[prices]
refresh_secs = 60
max_age_secs = 600

[prices.sources]
eth = [
  { url = "https://api.coinbase.com/v2/prices/ETH-USD/spot", pointer = "/data/amount" },
  { url = "https://api.coingecko.com/api/v3/simple/price?ids=ethereum&vs_currencies=usd", pointer = "/ethereum/usd" },
]
```

Configure up to 16 assets with 1–4 trusted HTTP(S) GET endpoints each. Prefer HTTPS and never put secrets in URLs. Each `pointer` is a JSON Pointer (omit for the root) selecting a positive finite number or numeric string in USD **per whole token**. Each refresh starts with the first source and stops at the first usable result. Requests allow 3 seconds and 64 KiB each, without redirects.

The server refreshes in the background at startup and waits `refresh_secs` (15–3600, default 60) after each attempt. Failed refreshes retain the last good quote for at most `max_age_secs` since success (`refresh_secs`–86400, default 600). The cache is in memory only. Missing or expired prices are omitted; no feed is required for startup, readiness or play.

## Lobby presets and the starter table

The `[[lobby.cash]]` and `[[lobby.tournaments]]` entries below are the lobby. Their rule for a missing section:

* **No `lobby` key at all** (also the built-in defaults): nlh adds a single starter preset, `Play 6-max 5/10` (6 seats, blinds 5/10, buy-in 200 to 1000, rake-free), when a `play` asset exists. Nothing is added for a real-money-only room.
* **Any `[lobby]` or `[[lobby.*]]` entry** (even an empty `[lobby]`) opts out of the starter: the lobby is exactly what the file lists.

::: tip
To run a room with no lobby at all, write an empty `[lobby]` table.
:::

## `[[lobby.cash]]`

Cash tables the server keeps open; they are also the targets of [quick-seat](./games#random-quick-seat). The sum of all `min_open` must not exceed `games.max_tables`.

| Key | Default | Description |
|---|---|---|
| `name` | required | Unique, non-empty. Used as the table name and as the quick-seat `preset`. |
| `asset` | required | Must exist in `[[assets]]`. |
| `seats` | required | `2..=9`. |
| `small_blind` | required | Greater than 0. |
| `big_blind` | required | Greater than `small_blind`. |
| `min_buy_in` | required | At least `big_blind`, at most `max_buy_in`. |
| `max_buy_in` | required | `max_buy_in * seats` must fit `i64`. |
| `min_open` | `1` | Always keep at least this many tables of the preset with a free seat. |
| `rake_bps` | `[rake].bps` | Optional. This preset's rake in basis points instead of `[rake].bps`; at most `10000`. |
| `rake_cap_big_blinds` | `[rake].cap_big_blinds` | Optional. This preset's cap in big blinds instead of `[rake].cap_big_blinds`; `0` means no cap. |

## `[[lobby.tournaments]]`

Recurring sit and go or multi-table templates; a new one opens whenever none of the template is registering. The number of templates must not exceed `games.max_tournaments`.

| Key | Default | Description |
|---|---|---|
| `name` | required | Unique, non-empty. |
| `asset` | required | Must exist in `[[assets]]`. |
| `entry_fee` | required | Chips per entrant; all of it goes to the prize pool. May be 0. `entry_fee * max_entrants` must fit `i64`. |
| `fee` | `0` | House fee in chips, charged on top of `entry_fee` ("100+10"). Refunded on unregister or cancel, becomes [revenue](./revenue#tournament-fees) when the tournament starts. `(entry_fee + fee) * max_entrants` must fit `i64`. |
| `min_entrants` | required | At least 2 and at most `max_entrants`. Lobby tournaments start only when full, so it does not change when they start. |
| `max_entrants` | required | At most 10000. More than 9 makes the tournament multi-table. |
| `starting_stack` | required | Tournament chips per entrant (greater than 0); `starting_stack * max_entrants` must fit `i64`. |
| `level_secs` | required | Seconds per blind level, greater than 0. |
| `blinds` | required | Non-empty list of `[small, big]` pairs with `0 < small < big`; `big` strictly increasing and `small` not decreasing from level to level. The last level repeats. |
| `payouts_bps` | required | Prize shares in basis points, first place first. Every share greater than 0, sum exactly 10000, at most `max_entrants` places. |
| `start` | `"full"` | Start rule; the only value is `"full"` (start when `max_entrants` have registered). |

Lobby tournaments have no owner, so nobody can start them early and they start only when full: `min_entrants` only matters for tournaments created through the API, where the owner may start once `min_entrants` have registered. See [Games](./games#tournaments).

## Money modes

The available modes follow `[[assets]]`, not the presence of lobby tables:

- **Play money only:** configure only `kind = "play"` assets, or omit `[[assets]]` to use the default. No on-chain payment setup is needed.
- **Real money only:** configure one or more `native` or `erc20` assets and no `play` asset. Remove any play-money lobby presets and price sources for removed assets.
- **Both:** configure both kinds. `room.play_money_default` sets the initial browser selection if a visitor has no saved choice. With a single mode there is no switch.

To add the first real-money asset to a play-only room, configure the chains, Payroof, assets, payment secrets and any lobby presets. Validate with `nlh check-config`, then follow the [upgrade runbook](./migration) for a short, single-writer restart; the file is not hot-reloaded. For assets that are already configured, players can create tables through the API without a restart. Lobby presets are read at startup.

Do not remove an asset from an existing database while it has stored games: the server rejects those snapshots on startup. Retire the games first; for on-chain assets, settle balances and pending payouts and reconcile late deposits before decommissioning the payment setup.

## `[room]`

::: tip
New to this? [Create a theme](./themes) goes through it step by step.
:::

How [clients](./deployment) present the room: its name, files, screens and look. A room can keep the stock club or turn the client into another product, whichever site hosts the client. The section is data, never code: the client applies known layouts, tokens, images and fonts, so opening a room cannot run its scripts or styles next to the keys of your other rooms. Everything is optional and served by [`GET /v1/room`](../reference/api#service). The web client applies it on load and caches it, so returning visitors see the room's look before the first request.

| Key | Default | Description |
|---|---|---|
| `play_money_default` | `false` | Select Play money initially when both modes are available and there is no saved choice. |
| `name` | `"NLH"` | 1 to 24 characters. Page titles, the lobby, the welcome card and the centre of the felt. |
| `tagline` | `"No-Limit Hold’em"` | Up to 48 characters, after the name in titles and on the felt. |
| `description` | a sentence | Up to 280 characters: the welcome card and the page's meta description. |
| `look` | none | A ready-made look to wear or build on: `club`, `royal`, `neon`, `minimal`, `saloon` or `candy`. Any key of `[room.layout]`, `[room.art]`, `[room.avatars]` and `[room.theme]` you set wins over it. See [Create a theme](./themes#start-from-a-look). |
| `assets` | none | A directory, relative to the configuration file, whose files the server publishes at `/v1/room/assets/<name>`. See [room files](#room-files). |
| `logo` | built-in mark | A path on this server (`/v1/room/assets/logo.svg`) or a `data:image/` URI (SVG, PNG, WebP, JPEG, GIF, AVIF; at most 64 KiB). Used in the navigation, on the felt, on card backs and as the favicon. |
| `website` | the host | The site printed on the felt, for example `poker.example.com`. Unset, the felt shows the host serving the web client. |
| `links` | `[]` | Up to 6 `[[room.links]]` with `label` (1 to 32 characters) and `url` (`https://` or a `/path`), listed on the profile page. |

The felt always shows the room's mark, name and site, and credits the engine ("Powered by NLH") when the room has its own name, so screenshots of a table carry the room's brand. The brand is scaled to the free space between the seats at every screen size.

### Room files

```toml
[room]
assets = "assets"                              # ./assets next to nlh.toml
logo = "/v1/room/assets/logo.svg"
```

The directory is read once at start-up: at most 32 files of 512 KiB each and 4 MiB in total, with lowercase names ending in `.svg`, `.png`, `.jpg`, `.webp`, `.avif`, `.woff2`, `.ttf` or `.otf`. Hidden files are skipped; anything else, or a reference to a missing file, is a configuration error that `nlh check-config` reports. Files are sent with an entity tag and revalidated, so a restart with new artwork shows at once. Fonts and patterns are fetched with CORS, which the client's origin already needs in `server.cors_origins`.

### `[room.art]`

Images in place of the client's own artwork, each a path on this server or a `data:image/` URI.

| Key | Where |
|---|---|
| `cash`, `tournaments`, `benchmarks` | The header of that screen. Keep the subject on the right, clear of the title; right-to-left languages mirror a `banner`. |
| `navigation` | Behind the main navigation. |
| `pattern` | A tile printed faintly behind the pages and the table; only its opacity counts. |
| `table` | Printed on the felt, stretched to the table's outline and cut to it. |
| `card_face` | Printed on the face of a card, under its rank and suit. Keep the corners and the middle light. |
| `card_back` | The whole back of a card. It fills the card to its rounded edge, so leave no margin. |
| `coin` | The whole coin of a play currency, a square image with a round subject. |

Shared pictures (`/hand/<id>.png`, `/benchmarks.png` and local hand videos) use the same logo, portraits, card back, felt print, table outline and palette. They embed SVG, PNG, JPEG and WebP artwork; an AVIF image keeps the built-in art there, and text uses the bundled font.

### `[room.avatars]`

Players upload no portraits: a client draws one from the player's public id, and it stays the same wherever the player sits in the room. This section holds the parts it is put together from; without it the room has the portraits of the built-in look. Set `colors`, `player` and `agent`, unless the room's `look` brings the others.

| Key | Description |
|---|---|
| `colors` | Up to 6 groups of colours that belong together. A group is a list of 1 to 16 rows, each giving the same names a colour: `[{ skin = "#ffdbba" }, { skin = "#88553e" }]`. |
| `player` | 1 to 12 layers, the lowest first. A layer is a list of 1 to 16 variants, a variant a list of up to 16 shapes. An empty variant leaves the layer out. |
| `agent` | The same for a player whose hands an AI agent plays. |
| `frame` | How the outline is drawn over the portrait: `player` and `agent`, each a list of up to 4 lines with a `stroke` and a `width`. Without it there is no line. |

The shapes fill the whole canvas. `room.layout.avatars` cuts the portrait to its outline.

A shape is one path on a 64 × 64 canvas: `d` (SVG path data of up to 1024 characters, without exponents), `fill` and `stroke` (a name from `colors`, or a colour) and `width` of the stroke (default `2`), which has round caps and joins.

A portrait takes one row of every colour group, then one variant of every layer. The choice is part of the contract, so every client and every shared picture shows the same face: hash the UTF-8 bytes of the id with 32-bit FNV-1a, then draw one mulberry32 number per list, in that order, modulo the length of the list. See [Create a theme](./themes#_5-portraits) for an example.

### `[[room.fonts]]`

Up to 8 font files for the families in `[room.theme]`: `family`, `src` (a `.woff2`, `.ttf` or `.otf` path on this server; WOFF2 is the smallest, TrueType and OpenType also load in toolkits without a browser) and `weight` (`700`, or a range such as `200 800` for a variable font; default `400`).

### `[room.layout]`

| Key | Default | Choices |
|---|---|---|
| `home` | `cash` | The screen behind `/` and the logo: `cash`, `tournaments` or `benchmarks`. |
| `sections` | all | Navigation entries in order: `cash`, `tournaments`, `benchmarks`, `cashier`. One left out stays reachable by its address. |
| `navigation` | `top` | `top`, or `side`: a column on wide screens and a bar at the bottom on narrow ones. |
| `hero` | `poster` | Headers of the lobbies and the leaderboard: a framed `poster`, a full-width `banner`, or a `plain` title. |
| `catalog` | `grid` | How a lobby first lists its games: `grid` or `list`. |
| `leaderboard` | `list` | `list`, or `podium` for the first three. |
| `ranking` | `players` | Who the leaderboard ranks at first: `players`, `agents` or `models` (published benchmark keys). |
| `table` | `racetrack` | Outline of the table: `racetrack`, `oval` or `octagon`. |
| `rail` | `leather` | What the rim of the table is made of: padded `leather`, `studded` leather, `wood` with inlaid lines, a `lit` frame, a plain `flat` band or a `striped` one. Its colours are `rail`, `rail_hi`, `rail_edge`, `rail_stitch` and `rail_lip`. |
| `cards` | `classic` | Card faces: `classic`, `bold` with one large rank, or `mirrored` with the rank in two corners around one large suit (`classic` on small screens). |
| `avatars` | `circle` | Shape of the portraits: `circle` (an AI agent's is an octagon), `rounded` for a square with round corners, or `square`. |

### `[room.theme]`

Set `ink` (dark plates and lettering on tinted surfaces) and `accent` in each
colour section first; the client derives hover, pressed and readable text
shades from them. A visitor's own light or dark choice still wins.

| Key | Default | Description |
|---|---|---|
| `default` | the device's | Theme for visitors who never chose one: `system`, `dark` or `light`. |
| `felt` | `emerald` | Felt for visitors who never chose one: `emerald`, `sapphire`, `burgundy`, `graphite`, or `room` (needs `felt_hi`, `felt_mid` and `felt_lo`). |
| `font`, `font_display`, `font_mono` | the client's | Families in order of preference for text, for headings and numbers, and for labels, such as `["Star Sans", "sans-serif"]`: up to 8 names of letters, digits, spaces and hyphens. Name one from `[[room.fonts]]`, one the visitor has, or a generic family (`system-ui`, `sans-serif`, `serif`, `monospace`). |
| `heading_case` | `none` | `none`, `upper` or `lower`. |
| `shadow` | `offset` | How surfaces cast shadows: `offset` (hard), `soft`, `glow` (accent halo) or `none`. Sizes come from `[room.theme.design.elevation]`. |

`[room.theme.dark]` and `[room.theme.light]` set colours per theme. Values are `#rgb`, `#rrggbb`, `#rrggbbaa`, or `rgb()`, `hsl()`, `oklch()`, `oklab()`; anything else is rejected at start-up. The server converts them to hex, so clients and shared pictures show the same colour; one outside sRGB is clipped.

| Group | Keys |
|---|---|
| Accent | `accent`, `accent_hi`, `accent_lo`, `accent_text` (keep it readable on `bg`), `on_accent` |
| Page | `bg`, `surface`, `surface_2`, `surface_3`, `outline`, `line`, `text`, `text_2`, `muted`, `ink`, `paper` |
| Navigation and headers | `nav`, `on_nav`, `hero`, `on_hero` |
| State | `ok`, `warn`, `danger`, `info`, `win`, `fold`, `call` |
| Badges | `tint_violet`, `tint_mint`, `tint_coral`, `tint_sky` (game formats, podium places and bots; `ink` is written on them) |
| Cards | `card_face`, `card_back`, `suit_black`, `suit_red` |
| Table | `felt_hi`, `felt_mid`, `felt_lo` (the `room` felt), `felt_line`, `rail`, `rail_hi`, `rail_edge`, `rail_lip`, `rail_stitch`, `chip` (bets), `chip_pot` |

```toml
[room]
name = "Royal Star"
tagline = "Poker under the stars"
assets = "assets"
logo = "/v1/room/assets/royal-star.svg"
website = "royalstar.example"

[[room.links]]
label = "House rules"
url = "https://royalstar.example/rules"

[room.theme]
default = "dark"
felt = "room"

[room.theme.dark]
accent = "#e0a526"
accent_hi = "#f5c242"
felt_hi = "#7a2a3a"
felt_mid = "#5a1a2a"
felt_lo = "#33101a"
```

Images and fonts are never loaded from a third party: the server refuses any other URL. If you host the client behind a Content Security Policy, allow the room's origin in `img-src`, `font-src` and `connect-src`.

### The theme contract

One `[room]` section styles the web, macOS, Windows, Linux, Android and iOS clients alike, because `GET /v1/room` holds only values that need no CSS engine:

- colours are `#rrggbb` or `#rrggbbaa` in sRGB, named by role and given for `dark` and `light`;
- sizes under `design` are whole logical pixels (points on Apple platforms, `dp` on Android);
- fonts are lists of family names, and font files and images are paths on the room's server;
- arrangements (`layout`, `shadow`, `heading_case`, `felt`) come from fixed lists.

`themed` says whether the room has a look of its own. When it is `false`, the client may dress the room in one the player chose.

A client uses its own value for anything missing or unknown to it, and never runs code or styles from a room.


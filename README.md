<div align="center">

# NLH

**A crypto [N]o-[L]imit [H]old'em server in one static Rust binary: cash tables, multi-table tournaments, native-coin (ETH, POL, BNB) and ERC-20 bankrolls on several EVM chains, hot-wallet payouts.**

[![CI](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml/badge.svg)](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml)
[![Release](https://github.com/NLH-rs/NLH/actions/workflows/release.yml/badge.svg)](https://github.com/NLH-rs/NLH/actions/workflows/release.yml)
[![Docs](https://github.com/NLH-rs/NLH/actions/workflows/docs.yml/badge.svg)](https://NLH-rs.github.io/NLH/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[Documentation](https://NLH-rs.github.io/NLH/) · [HTTP API](docs/reference/api.md) · [WebSocket API](docs/reference/websocket.md) · [MCP](docs/reference/mcp.md) · [AI agents](docs/guide/agents.md) · [Configuration](nlh.example.toml) · [Changelog](CHANGELOG.md)

</div>

NLH is a headless poker backend: players, AI agents and front ends talk to a JSON HTTP API (or MCP), nlh runs the tables, keeps the ledger and moves the money. It starts with play chips and zero configuration, and grows into a real-money setup by adding assets, a [Payroof](https://payroof.top) project and a hot wallet.

## Features

- **Cash tables** that run themselves: auto-deal, leave mid-hand, turn timeouts that check or fold and remove absent players, buy-in and rebuy limits.
- **Random quick-seat**: ask for a preset or an asset and blind size and get a uniformly random table with a free seat.
- **Hand history and replays**: every finished hand, cash and tournament, with the full action log, board, pots and showdown, at `GET /v1/hands`. Hole cards are private to their owner until the hand is old enough (a day by default; tournaments: after they finish), so history cannot feed live collusion. See [Games](docs/guide/games.md#hand-history-and-replays).
- **Unique names, player profiles and private notes**: names are unique case-insensitively, `GET /v1/players/{id}` is public, and each player keeps colour-labelled notes about others.
- **Proof of work against abuse**: sign-up and table or tournament creation need a solved [Altcha](https://altcha.org) challenge, checked in process on top of the per-IP rate limits.
- **Fair play**: one seat per account and table, a cap on simultaneous tables, anti-ratholing, optional one client address per table and tournament, random seating, a CSPRNG shuffle and shot clocks. See [Games](docs/guide/games.md#fair-play).
- **Multi-table tournaments** with random seating, time-based blind levels, independent tables, rebalancing and prize splits in basis points; recurring lobby templates.
- **Crypto bankrolls on several EVM chains** (Ethereum, Base, Polygon, Arbitrum, BNB Smart Chain, ...): play chips, native coins and ERC-20 tokens side by side, each with its own chip unit; deposit remainders are kept as dust.
- **One permanent deposit address per account**, credited exactly once from signed Payroof `confirmed` webhooks. nlh never holds deposit keys.
- **Payout workers**, one per chain: sign EIP-1559 transfers with one hot wallet (per-chain nonces, fee caps and estimated gas limits), persist them before broadcast, re-broadcast after restarts and refund reverted transfers. Optional **auto-withdraw** of cash-outs and prizes.
- **House revenue**: a configurable cash-game rake (basis points, capped in big blinds, no flop no drop, per-preset overrides), tournament fees charged on top of the entry fee and withdrawal fees, all booked in an append-only revenue ledger and reported by `GET /v1/admin/revenue`. See [Revenue](docs/guide/revenue.md).
- **AI agents at the table**: owners create **agent keys** that can play but never withdraw or change payout settings, and seats played with one carry an *AI* badge for everyone. Agents without a shell connect over **MCP** (`POST /mcp`: Claude, Cursor, Codex, opencode, ...), agents with a shell use the **`SKILL.md`** (curl and jq), long-running bots use the WebSocket runtime in `examples/agent`; `GET /v1/me/turns?wait=` wakes any of them on their turn, and `/llms.txt` points the way. The quickest start is the prompt on Profile, which already holds a working key (derived from your account key, so it is always shown again): the key, a link to `/skill.md` and the MCP URL for agents that cannot run commands. Agent views are compact (`?format=compact`) to save tokens. MCP clients with OAuth 2.1 (Claude, Claude Code, VS Code, Cursor) connect with just the URL: the owner approves in the browser, the app lists in Profile as an agent key and is disconnected by deleting it. See [AI agents](docs/guide/agents.md).
- **Voice and video at the table**: players seated together talk and see each other through a small built-in WebRTC SFU on one UDP port ([str0m](https://github.com/algesten/str0m), Opus and VP8, ICE-lite). Microphone and camera are requested only when a player turns them on; a camera becomes a big tile on the seat and the speaker's seat lights up. Play-chip tables by default. See [Voice and video](docs/guide/voice.md).
- **Real-time WebSocket push** (`GET /v1/ws`): subscribe to the lobby, tables, tournaments and your account and receive the same JSON as the REST endpoints, coalesced to the latest state. Bots authenticate with a bearer header, browsers with a single-use ticket; commands stay on HTTP. See [WebSocket API](docs/reference/websocket.md).
- **Append-only ledger** in a single SQLite file; every game change is committed atomically with its money movements, and `GET /v1/admin/treasury` verifies the accounting invariant (balances, escrow, holds, confirmed withdrawals and house revenue add up to deposits and grants).
- **Small and boring to run**: `FROM scratch` image of about 14 MB, non-root, read-only friendly, about 2 MiB of RSS when idle, built-in health check, graceful shutdown.
- **Browser poker room** in `web/`: static ES modules, no build step, strict-CSP friendly; mobile first with no header and no modals, dark and light casino themes, one-screen tables for 2 to 9 seats with collision-free seating, bet presets, pre-actions and a multi-table switcher, and a multi-chain cashier with virtual token lists and QR deposits. See [web/README.md](web/README.md).
- **Strict by default**: unknown config keys and request fields are rejected, secrets only from the environment or `*_FILE`, client mistakes are always 4xx.

## Quick start

### Docker, play chips

```sh
docker run -d --name nlh -p 8080:8080 -v nlh-data:/data ghcr.io/nlh-rs/nlh:0.11.0

curl -s localhost:8080/healthz
curl -s -X POST localhost:8080/v1/accounts -H "altcha: $(proof)" \
  -H 'content-type: application/json' -d '{"name":"alice"}'
# {"id":"…","name":"alice","token":"nlh_…"}   <- shown once
```

Sign-up is guarded by a small proof of work (`GET /v1/altcha`); [Getting started](docs/guide/getting-started.md) has the three-line `proof` helper used above, and `[altcha] enabled = false` switches it off for local experiments. Every new account gets 10,000 `play` chips; Getting started walks through the first hand.

### Docker Compose, with a config file and secrets

```yaml
services:
  nlh:
    image: ghcr.io/nlh-rs/nlh:0.11.0
    restart: unless-stopped
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    environment:
      NLH_CONFIG: /etc/nlh/nlh.toml
      NLH_PAYROOF_TOKEN_FILE: /run/secrets/payroof_token
      NLH_PAYROOF_WEBHOOK_SECRET_FILE: /run/secrets/payroof_webhook
      NLH_PAYOUT_PRIVATE_KEY_FILE: /run/secrets/payout_key
      NLH_ADMIN_TOKEN_FILE: /run/secrets/admin_token
    volumes:
      - nlh-data:/data
      - ./nlh.toml:/etc/nlh/nlh.toml:ro
    secrets: [payroof_token, payroof_webhook, payout_key, admin_token]
    ports: ["127.0.0.1:8080:8080", "3478:3478/udp", "3478:3478"]   # the voice ports only with voice on
    healthcheck:
      test: ["CMD", "/usr/local/bin/nlh", "healthcheck"]
      interval: 15s
      timeout: 3s
      retries: 3
volumes:
  nlh-data:
secrets:
  payroof_token: { file: ./secrets/payroof_token }
  payroof_webhook: { file: ./secrets/payroof_webhook }
  payout_key: { file: ./secrets/payout_key }
  admin_token: { file: ./secrets/admin_token }
```

Start from [`nlh.example.toml`](nlh.example.toml) for `nlh.toml`. More in [Deployment](docs/guide/deployment.md).

### From crates.io or source

```sh
cargo install nlh                 # Rust 1.95 or newer
nlh check-config                  # validate the config (and secrets) without starting
nlh --config nlh.toml             # serve; with no file, built-in play-chip defaults

# or from a checkout
cargo build --release --locked && ./target/release/nlh
```

The CLI is `nlh [serve] [--config FILE]`, `nlh check-config` and `nlh healthcheck [URL]`. The config file is `--config`, else `$NLH_CONFIG`, else `./nlh.toml`; `$NLH_BIND` overrides `server.bind`.

## Crypto setup in five steps

Full walkthrough: [Payments](docs/guide/payments.md).

1. **Payroof project.** Create a project with an EVM watch root and an API credential with the `references` permission; set `NLH_PAYROOF_TOKEN` and `[payroof] project`.
2. **Webhook.** Register `https://your.host/v1/payroof/webhook` for `confirmed` events and put the returned `whsec_…` secret in `NLH_PAYROOF_WEBHOOK_SECRET`.
3. **Chains and assets.** In `nlh.toml` add one `[[chains]]` per network (id, RPC, payout fees) and one `[[assets]]` per coin or token with its `chain`, chip `unit`, withdrawal limits and fee. A native coin other than ETH sets its SLIP-44 coin type (`slip44 = 966` for POL, `714` for BNB); `explorer_url` on a chain lets clients link transactions. `nlh.example.toml` is a complete multi-chain example.
4. **Hot wallet.** Generate a dedicated key, fund it with a float (gas plus the tokens you pay out) and set `NLH_PAYOUT_PRIVATE_KEY`.
5. **Run and verify.** `nlh check-config`, start the server, watch `/readyz` and `GET /v1/admin/treasury` (needs `NLH_ADMIN_TOKEN`).

## API at a glance

Bearer tokens (`Authorization: Bearer nlh_…`), JSON bodies, errors as `{"error":"snake_code","message":"…"}`. Everything is documented in the [HTTP API reference](docs/reference/api.md).

| Area | Endpoints |
|---|---|
| Service | `GET /healthz`, `GET /readyz`, `GET /v1/assets`, `GET /v1/room`, `GET /v1/altcha` |
| Account | `POST /v1/accounts` (with an `Altcha` header), `GET /v1/me`, `POST /v1/me/token`, `PUT /v1/me/payout` |
| AI agents | `GET` `POST /v1/me/agent-keys`, `GET /v1/me/agent-keys/default`, `DELETE /v1/me/agent-keys/{id}`, `GET /v1/me/turns?wait=` (long poll), `POST /mcp` (MCP), `GET /` and `GET /llms.txt` (the guide), `GET /skill.md`, `GET /table/{id}` and `GET /tournament/{id}[/table/{n}]` (a guide for one game) |
| Players | `GET /v1/players/{id}` (id or name), `GET /v1/me/notes`, `PUT` `DELETE /v1/me/notes/{player}` |
| Hand history | `GET /v1/hands` (`?table=` `?tournament=` `?player=` `before` `limit`), `GET /v1/hands/{id}` |
| Payments | `GET /v1/deposit-address`, `GET /v1/deposits`, `POST` `GET` `DELETE /v1/withdrawals[/{id}]`, `POST /v1/payroof/webhook` |
| Cash tables | `GET /v1/games`, `GET /v1/games/{id}`, `GET` `POST /v1/tables` (`POST` needs `Altcha`), `POST /v1/tables/seat`, `GET` `DELETE /v1/tables/{id}`, `POST /v1/tables/{id}/join` `rebuy` `leave` `actions` |
| Tournaments | `GET` `POST /v1/tournaments` (`POST` needs `Altcha`), `GET /v1/tournaments/{id}`, `POST …/register` `unregister` `start` `cancel`, `GET …/tables/{table}`, `POST …/tables/{table}/actions` |
| Voice and video | `POST /v1/tables/{id}/voice`, `POST /v1/tournaments/{id}/tables/{table}/voice` (SDP offer in, answer out; seated players only) |
| Real time | `GET /v1/ws` (upgrade; bearer header or `?ticket=`), `POST /v1/ws/ticket`. Topics: `lobby`, `table:<id>`, `tournament:<id>`, `tournament:<id>:table:<n>`, `account` |
| Admin | `GET /v1/admin/treasury`, `GET /v1/admin/revenue`, `GET /v1/admin/deposits`, `GET /v1/admin/withdrawals` |

Chip amounts in JSON are numbers; base-unit (wei) amounts and admin sums are decimal strings. Pushing is read-only: `{"op":"subscribe","topic":"table:<id>"}` answers with `snapshot` and then `update` frames whose `data` equals the REST response, while joins and actions stay on HTTP.

Actions are `{"revision":N,"action":{"type":"fold"|"check"|"call"|"all_in"}}` or `{"type":"raise","to":N}` (an opening bet is a raise).

## Configuration

Every key, with its default and constraints, is in [`nlh.example.toml`](nlh.example.toml) and the [configuration guide](docs/guide/configuration.md). Unknown keys are rejected and every problem is reported with its key path. Secrets are never read from the file:

| Variable | Purpose |
|---|---|
| `NLH_ADMIN_TOKEN` | Enables `/v1/admin/*` |
| `NLH_PAYROOF_TOKEN` | Payroof API token (with on-chain assets) |
| `NLH_PAYROOF_WEBHOOK_SECRET` | `whsec_…` webhook secret (with on-chain assets) |
| `NLH_PAYOUT_PRIVATE_KEY` | Hot wallet key; without it payouts are off |
| `NLH_ALTCHA_HMAC_KEY` | Signs proof-of-work challenges (32+ bytes); random per process without it |

Each also accepts `NAME_FILE=/path/to/secret` (Docker and Kubernetes secrets). Also: `NLH_CONFIG`, `NLH_BIND`, `RUST_LOG`.

House revenue and push updates have their own sections:

```toml
[rake]                    # cash games; lobby presets may set rake_bps / rake_cap_big_blinds
bps = 500                 # 5%; 0 disables
cap_big_blinds = 3        # 0 = no cap
no_flop_no_drop = true

[tournaments]
fee_bps = 1000            # fee of API-created tournaments: 10% of the entry fee, on top

[websocket]
enabled = true
max_connections = 1000
max_subscriptions = 32
ping_interval_secs = 20
max_missed_pongs = 2
ticket_ttl_secs = 30
max_message_bytes = 4096
```

Lobby tournament templates set their own `fee` and, having no owner, start only when full.

Agents and voice chat:

```toml
[server]
public_url = "https://api.example.com"   # absolute links in /llms.txt, /skill.md and MCP; the OAuth issuer
web_url = "https://play.example.com"     # the web client: with public_url turns on OAuth for MCP clients

[accounts]
max_agent_keys = 5

[voice]                   # table voice and video chat (WebRTC SFU)
enabled = true
udp_bind = "0.0.0.0:3478"
public_addr = "203.0.113.7:3478"         # the address browsers send media to: the host's public IP
real_money = false        # play-chip tables only (voice can carry collusion)
```

## Development

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked                       # unit + HTTP integration tests (tests/api)

e2e/run.sh --players 20 --duration-secs 90   # Docker + Anvil + Payroof simulation incl. WebSocket bots and rake/fee checks, see e2e/README.md

cd docs && npm ci && npm run docs:build      # documentation site (VitePress); npm run docs:dev to preview
```

The end-to-end harness needs Docker and a Payroof image; see [e2e/README.md](e2e/README.md) and the [testing guide](docs/guide/testing.md).

## Project layout

```text
.
├── src/
│   ├── api/          HTTP handlers, WebSocket push, MCP server, auth, error mapping, rate limits
│   ├── poker/        pure rules: hand engine, cash tables, tournaments, RNG
│   ├── games/        live game registry, auto-dealing driver, lobby
│   ├── voice/        table voice and video chat: WebRTC SFU on str0m
│   ├── altcha.rs     proof-of-work challenges and verification
│   ├── history.rs    hand history: stored hands and the reveal policy
│   ├── store/        SQLite ledger, revenue, accounts, deposits, withdrawals
│   ├── chain/        EVM JSON-RPC, addresses, transaction signing
│   ├── payout.rs     hot wallet payout worker
│   ├── payroof.rs    deposit addresses and webhook verification
│   ├── config.rs     nlh.toml schema, validation, secrets
│   └── cli.rs        serve, check-config, healthcheck
├── migrations/       SQLite schema, applied at startup
├── tests/api/        HTTP integration tests
├── e2e/              Docker Compose + Rust end-to-end simulator
├── examples/agent/   reference AI agent runtime (Node, no dependencies)
├── skills/           SKILL.md for agents that use a shell
├── web/              static browser client (no build step), deployed at nlhe.top
├── docs/             VitePress documentation site
├── nlh.example.toml  every configuration key
└── Dockerfile        static musl build, FROM scratch
```

## Security notes

- **Hot wallet float.** The payout key signs withdrawals automatically. Keep only a float in that wallet, use a dedicated key, set `max_withdrawal` and `max_fee_per_gas_gwei` conservatively, and watch `GET /v1/admin/treasury`. Deposit addresses are watch-only; nlh holds no deposit keys.
- **Secrets** come from the environment or `*_FILE` paths (use Docker or Kubernetes secrets), never from the TOML or the image, and are never logged.
- **TLS and reverse proxy.** nlh speaks plain HTTP. Terminate TLS in front of it, keep `/v1/admin/*` private and make the webhook reachable by Payroof over HTTPS. Rate limits are per client address: list the proxy in `server.trusted_proxies` so its `X-Forwarded-For` names the client.
- **Agents and voice.** Give agents agent keys, never the account key: an agent key cannot withdraw, change the payout address, rotate keys or create other keys, and the owner revokes it in one click. Voice chat at real-money tables lets players share hole cards, so it is off there unless `[voice] real_money = true`.
- **Backups.** The SQLite file is the ledger; back it up with `sqlite3 … ".backup …"` (not a plain copy) and run one instance per database.

## License

[MIT](LICENSE) © A.Aurelions

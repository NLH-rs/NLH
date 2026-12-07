# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [0.3.0] - 2026-12-07

### Added

- `GET /v1/games`: the cash games, tables grouped by asset, preset, size and
  stakes with table, player and free-seat counts. The `lobby` WebSocket topic
  carries them as `games`, so lobbies scale to any number of tables.

### Changed

- The web client is redesigned as a poker room: mobile first, dark and light
  themes, a casino-floor background and the brand on the felt. The table
  screen fits one viewport with collision-free seat placement for 2 to 9
  seats, a fixed action dock with bet sizing, and seat-tap buy-ins. Networks,
  tokens and tables are chosen with chips and searchable virtual lists instead
  of `<select>`, so thousands of tokens and tables stay usable.

### Fixed

- Web client: a table push older than the state on screen no longer replaces
  it, so the buttons of a fresh join or action appear without a reload;
  tournament players follow their table when the tournament starts, when they
  are moved and when they are knocked out.

## [0.2.0] - 2026-12-07

First public release.

### Added

- Several EVM chains at once (`[[chains]]`, for example Base and Arbitrum). Every
  on-chain asset names its `chain`; the same token on two chains is two assets
  with separate balances. One Payroof deposit address per account serves every
  chain, and `GET /v1/deposit-address` lists the chains and their assets.
- One payout worker per chain, all signing with the same hot wallet and keeping
  an independent nonce sequence per chain. Withdrawals carry their `chain_id`.
- Per-chain payout fees (`max_fee_per_gas_gwei`, `priority_fee_gwei`) in gwei
  with up to 9 decimals, for L2s whose fees are a fraction of a gwei.
- Gas limits follow `eth_estimateGas` plus 25% when that is above the configured
  minimum, so plain transfers succeed on Arbitrum, which charges L1 data as gas.
- `server.trusted_proxies`: behind a reverse proxy, rate limits apply to the
  client named in `X-Forwarded-For` instead of the proxy.
- Multi-asset accounts: play chips, native coins and ERC-20 tokens, each with a
  configurable chip unit. Deposit remainders are recorded as dust.
- Deposits credited from signed Payroof `confirmed` webhooks with exactly-once
  receipts.
- Hot-wallet payouts that persist signed EIP-1559 transfers before broadcast,
  re-broadcast after restarts, wait for confirmations and refund reverted
  transfers; automatic withdrawal of cash-outs and tournament prizes.
- Self-running cash tables: automatic dealing, leaving mid-hand, timeouts that
  remove absent players, and random quick-seat matchmaking.
- Multi-table tournaments with random seating, time-based blind levels,
  independent tables and rebalancing, plus recurring lobby templates.
- House revenue: cash-game rake, tournament fees and withdrawal fees, booked in
  an append-only revenue ledger and reported per asset.
- WebSocket push of table, tournament, lobby and account updates.
- Optional CORS allow-list (`server.cors_origins`) for browser front ends.
- An admin treasury report that checks the ledger invariant per asset.
- A static `FROM scratch` Docker image, a Docker Compose end-to-end simulation on
  Anvil and Payroof, and a VitePress documentation site.
- The end-to-end harness's `bootstrap-payroof` works against HTTPS Payroof
  deployments.

[0.3.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.3.0
[0.2.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.2.0

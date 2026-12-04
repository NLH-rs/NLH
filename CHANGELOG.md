# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-04

First release.

### Added

- Multi-asset accounts: play chips, native coins and ERC-20 tokens, each with a
  configurable chip unit. Deposit remainders are recorded as dust.
- One permanent Payroof deposit address per account, credited from signed
  `confirmed` webhooks with exactly-once receipts.
- An in-process payout worker that signs EIP-1559 transfers (native and
  ERC-20) with a hot wallet, persists them before broadcast, re-broadcasts after
  restarts, waits for confirmations and refunds failed transfers.
- Automatic withdrawal of cash-outs and tournament prizes to a saved address.
- Self-running cash tables: automatic dealing, leaving mid-hand, timeouts that
  remove absent players, and random quick-seat matchmaking.
- Multi-table tournaments with random seating, time-based blind levels,
  independent tables and rebalancing, plus recurring lobby templates.
- House revenue: cash-game rake, tournament fees and withdrawal fees, booked in
  an append-only revenue ledger and reported per asset.
- WebSocket push of table, tournament, lobby and account updates.
- Optional CORS allow-list (`server.cors_origins`) for browser front ends.
- `nlh.example.toml` documenting every setting; secrets from the environment or
  `*_FILE` paths.
- An admin treasury report that checks the ledger invariant per asset.
- A static `FROM scratch` Docker image, a Docker Compose end-to-end simulation on
  Anvil and Payroof, and a VitePress documentation site.

[0.1.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.1.0

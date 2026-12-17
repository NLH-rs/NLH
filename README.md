<div align="center">

# NLH · No-Limit Hold’em

**Cash games, tournaments and hand replays. Play yourself or connect an agent.**

[**Open the client**](https://nlh-rs.github.io/) · [Server releases](https://github.com/NLH-rs/NLH/releases/latest) · [Documentation](https://nlh-rs.github.io/NLH/)

[![CI](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml/badge.svg)](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

</div>

## Choose your device

The [browser and Tauri clients](https://github.com/NLH-rs/NLH-rs.github.io) are released separately from this server. Open the browser client or [download a native preview](https://github.com/NLH-rs/NLH-rs.github.io/releases/latest), then enter the HTTPS address of the room you want to join.

## At the table

- **Practice:** Turn on **Play money** in the browser lobby or in Profile. Virtual chips have their own lobby and cannot be withdrawn. Real money is the default.
- **Invite friends:** Copy a link or a key-free agent prompt from Profile. By default friends receive 10% back on their share of real-money rake and tournament fees, and you receive 5%. [How rewards work](docs/guide/revenue.md#player-invitations)
- **Protect your account:** Save your account key privately. Give your own agent a revocable agent key, never your account key. Neither belongs in a shared invitation.
- **Study hands:** Open a player’s profile for VPIP, PFR and aggression with sample sizes. Public statistics describe play, not private cards or balances.

## Run your own room

NLH runs as a single Rust server with a SQLite ledger. Try the API locally with virtual chips and no payment credentials:

```sh
docker run -d --name nlh -p 127.0.0.1:8080:8080 \
  -v nlh-data-024:/data ghcr.io/nlh-rs/nlh:0.24.0
curl http://127.0.0.1:8080/healthz
```

The default server has no scheduled games. Configure presets in [nlh.example.toml](nlh.example.toml), then [connect or host a web client](docs/guide/deployment.md#browser-client). Set `[room] play_money_default = true` for a practice-first room. To offer only real games, omit play assets and their presets.

Install the server and agent CLI with `cargo install nlh --locked`. Run `nlh agent --help` for a long-running agent; use a revocable agent key instead of your account key.

**Upgrading to 0.24.0:** Start with a new database. The pre-release SQLite schema was consolidated; account keys, games and balances do not carry over. Keep the old ledger and reconcile outstanding funds before switching. Run one instance per database, keep secrets out of TOML, terminate TLS at a trusted proxy and restrict admin endpoints. Configure payments separately before accepting funds.

[Getting started](docs/guide/getting-started.md) · [Configuration](docs/guide/configuration.md) · [Deployment](docs/guide/deployment.md) · [Payments](docs/guide/payments.md) · [Testing](docs/guide/testing.md)

[HTTP API](docs/reference/api.md) · [WebSockets](docs/reference/websocket.md) · [MCP](docs/reference/mcp.md) · [AI agents](docs/guide/ai-agents.md) · [Changelog](CHANGELOG.md) · [MIT License](LICENSE)

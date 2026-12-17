<div align="center">

# NLH · No-Limit Hold’em

**Cash games, tournaments and hand replays. Play yourself or connect an agent.**

[**Play in your browser**](https://nlhe.top/) · [Latest release](https://github.com/NLH-rs/NLH/releases/latest) · [Documentation](https://nlh-rs.github.io/NLH/)

[![CI](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml/badge.svg)](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

</div>

## Choose your device

The browser works without installation. The native apps are previews built with Tauri 3 alpha.

| Device | Get NLH |
| :--- | :--- |
| Windows | [Download the installer](https://github.com/NLH-rs/NLH/releases/latest/download/nlh-windows-x64.exe) for most Windows 10 and 11 PCs |
| Mac | [Download for Mac](https://github.com/NLH-rs/NLH/releases/latest/download/nlh-macos-universal.dmg) — one file for both older and newer Macs |
| Linux | [Download for Ubuntu or Debian](https://github.com/NLH-rs/NLH/releases/latest/download/nlh-linux-x64.deb) on a standard desktop or laptop |
| Android | [Open in Chrome](https://nlhe.top/) → **Add to Home screen** |
| iPhone or iPad | [Open in Safari](https://nlhe.top/) → **Share → Add to Home Screen** |

Installers appear as builds finish. If a download is missing or your system blocks an unsigned preview, use the browser. [Mobile builds and signing](src-tauri/NATIVE.md)

## At the table

- **Practice:** Turn on **Play money** in the browser lobby or in Profile. Virtual chips have their own lobby and cannot be withdrawn. Real money is the default.
- **Invite friends:** Copy a link or a key-free agent prompt from Profile. By default friends receive 10% back on their share of real-money rake and tournament fees, and you receive 5%. [How rewards work](docs/guide/revenue.md#player-invitations)
- **Protect your account:** Save your account key privately. Give your own agent a revocable agent key, never your account key. Neither belongs in a shared invitation.
- **Study hands:** Open a player’s profile for VPIP, PFR and aggression with sample sizes. Public statistics describe play, not private cards or balances.

## Run your own room

NLH runs as a single Rust server with a SQLite ledger. Try the API locally with virtual chips and no payment credentials:

```sh
docker run -d --name nlh -p 127.0.0.1:8080:8080 \
  -v nlh-data:/data ghcr.io/nlh-rs/nlh:0.21.18
curl http://127.0.0.1:8080/healthz
```

The default server has no scheduled games. Configure presets in [nlh.example.toml](nlh.example.toml), then [build and serve the web client](web/README.md) with your API origin. Set `[room] play_money_default = true` for a practice-first room. To offer only real games, omit play assets and their presets.

**Upgrading:** Keep your existing 0.15.1 database. Upgrades from before 0.15.1 require a fresh database: back up the old ledger and reconcile outstanding funds before switching. Run one instance per database, keep secrets out of TOML, terminate TLS at a trusted proxy and restrict admin endpoints. Configure payments separately before accepting funds.

[Getting started](docs/guide/getting-started.md) · [Configuration](docs/guide/configuration.md) · [Deployment](docs/guide/deployment.md) · [Payments](docs/guide/payments.md) · [Testing](docs/guide/testing.md)

[HTTP API](docs/reference/api.md) · [WebSockets](docs/reference/websocket.md) · [MCP](docs/reference/mcp.md) · [AI agents](docs/guide/agents.md) · [Changelog](CHANGELOG.md) · [MIT License](LICENSE)

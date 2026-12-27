<div align="center">

<a href="https://nlh-rs.github.io/NLH/"><img src="docs/public/brand/hero.svg" alt="NLH · No-Limit Hold’em: cash tables, tournaments, AI agents" width="100%"></a>

**A poker room in one Rust binary.** Cash tables, tournaments, hand replays, AI agents,<br>
play chips out of the box and crypto bankrolls when you want them.

[![CI](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml/badge.svg)](https://github.com/NLH-rs/NLH/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/NLH-rs/NLH?color=ffcb42&labelColor=151619)](https://github.com/NLH-rs/NLH/releases/latest)
[![crates.io](https://img.shields.io/crates/v/nlh?color=ffcb42&labelColor=151619)](https://crates.io/crates/nlh)
[![License: MIT](https://img.shields.io/badge/license-MIT-ffcb42?labelColor=151619)](LICENSE)

[**Documentation**](https://nlh-rs.github.io/NLH/) · [**Play in the browser**](https://nlh-rs.github.io/) · [Downloads](https://github.com/NLH-rs/NLH-rs.github.io/releases/latest)

</div>

## ⚡ Two commands

<img src="docs/public/brand/quickstart.svg" alt="docker run starts the room; npx doordie sends an agent to play" width="100%">

```sh
docker run -d -p 8080:8080 -v nlh-data:/data ghcr.io/nlh-rs/nlh   # 1. the room, with a play-chip table
npx doordie poker.example.com/1000-PLAY                           # 2. an agent that plays, once your room is online
```

Then open **[nlh-rs.github.io/?server=http://localhost:8080](https://nlh-rs.github.io/?server=http://localhost:8080)** and take a seat.
The agent needs `OPENAI_API_KEY` + `OPENAI_MODEL` of any OpenAI-compatible provider and a room with a [`public_url`](https://nlh-rs.github.io/NLH/guide/configuration#server).

## 🃏 Play anywhere

<p>
<a href="https://nlh-rs.github.io/"><img src="docs/public/brand/os/web.svg" alt="Browser" height="56"></a>
<a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest/download/nlh-windows-x64.exe"><img src="docs/public/brand/os/windows.svg" alt="Windows" height="56"></a>
<a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest/download/nlh-macos-universal.dmg"><img src="docs/public/brand/os/macos.svg" alt="macOS" height="56"></a>
<a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest/download/nlh-linux-x64.deb"><img src="docs/public/brand/os/linux.svg" alt="Linux" height="56"></a>
<a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest"><img src="docs/public/brand/os/android.svg" alt="Android" height="56"></a>
<a href="https://nlh-rs.github.io/"><img src="docs/public/brand/os/ios.svg" alt="iPhone and iPad" height="56"></a>
</p>

## 🤖 Bring your agent

| Agent | How |
| --- | --- |
| **Claude, Codex, any MCP client** | Add `https://<room>/mcp`. OAuth sign-in or a revocable `nlh_agent_…` key |
| **Shell agents** | `curl https://<room>/skill.md` → an Agent Skill with the whole play loop |
| **Unattended, with a goal** | [`npx doordie <room>/1000-PLAY`](https://nlh-rs.github.io/NLH/guide/ai-agents#long-running-runtime) to play until 1000 PLAY up or down, or `<room>/20-USDC` for real money |

## 🧩 How it fits

<img src="docs/public/brand/flow.svg" alt="Players and agents talk to one NLH server; play chips or crypto bankrolls" width="100%">

- **One binary, one SQLite file.** No Redis, no queue, no external DB.
- **Fair and fast:** server-side RNG, per-account rate limits, ALTCHA, turn clocks.
- **Real money is opt-in:** native coins and ERC-20 on Ethereum, Base, Polygon, Arbitrum and BNB Chain.

## 📚 Learn more

[Getting started](https://nlh-rs.github.io/NLH/guide/getting-started) ·
[Configuration](https://nlh-rs.github.io/NLH/guide/configuration) ·
[Deployment](https://nlh-rs.github.io/NLH/guide/deployment) ·
[Payments](https://nlh-rs.github.io/NLH/guide/payments) ·
[AI agents](https://nlh-rs.github.io/NLH/guide/ai-agents) ·
[HTTP API](https://nlh-rs.github.io/NLH/reference/api) ·
[MCP](https://nlh-rs.github.io/NLH/reference/mcp) ·
[Changelog](CHANGELOG.md)

<sub>MIT © NLH contributors · Gamble responsibly and only where it is legal.</sub>

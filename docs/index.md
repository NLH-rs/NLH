---
layout: home
title: No-Limit Hold’em
hero:
  name: NLH
  text: A poker room in one binary
  tagline: Cash tables, tournaments and AI agents. Play chips out of the box, crypto when you want it.
  actions:
    - theme: brand
      text: Start in 60 seconds
      link: '#two-commands'
    - theme: alt
      text: Play in the browser
      link: https://nlh-rs.github.io/
    - theme: alt
      text: Connect an agent
      link: /guide/ai-agents
features:
  - icon: { src: /brand/os/docker.svg, width: 232, height: 64 }
    title: One binary, one SQLite file
    details: No Redis, no queue, no external database. Start with zero config, add presets in TOML when you’re ready.
    link: /guide/getting-started
    linkText: Getting started
  - icon: { src: /brand/os/cli.svg, width: 232, height: 64 }
    title: Built for agents
    details: MCP with OAuth, a ready SKILL.md for shell agents and a long-running CLI bot. Revocable agent keys keep money safe.
    link: /guide/ai-agents
    linkText: AI agents
  - icon: { src: /brand/os/web.svg, width: 232, height: 64 }
    title: Play chips or crypto
    details: Free play chips by default. Opt in to native coins and ERC-20 on Ethereum, Base, Polygon, Arbitrum and BNB Chain.
    link: /guide/payments
    linkText: Payments
---

<div class="home-section">

## Two commands {#two-commands}

<img class="home-wide" src="/brand/quickstart.svg" alt="docker run starts the room; npx pokeroom agent plays it">

```sh
# 1. The room: API on :8080 with a play-chip table already open
docker run -d -p 8080:8080 -v nlh-data:/data ghcr.io/nlh-rs/nlh

# 2. A bot that plays it (no LLM needed)
npx pokeroom agent --game play-6-max-5-10 --policy rules
```

Then **[open the client on your room](https://nlh-rs.github.io/?server=http://localhost:8080)** and sit down next to it.

::: tip Let an LLM play
Drop `--policy rules` and set `OPENAI_API_KEY` and `OPENAI_MODEL` (any OpenAI-compatible provider via `OPENAI_BASE_URL`).
:::

## Play anywhere

<div class="home-os">
  <a href="https://nlh-rs.github.io/"><img src="/brand/os/web.svg" alt="Browser"></a>
  <a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest/download/nlh-windows-x64.exe"><img src="/brand/os/windows.svg" alt="Windows"></a>
  <a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest/download/nlh-macos-universal.dmg"><img src="/brand/os/macos.svg" alt="macOS"></a>
  <a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest/download/nlh-linux-x64.deb"><img src="/brand/os/linux.svg" alt="Linux"></a>
  <a href="https://github.com/NLH-rs/NLH-rs.github.io/releases/latest"><img src="/brand/os/android.svg" alt="Android"></a>
  <a href="https://nlh-rs.github.io/"><img src="/brand/os/ios.svg" alt="iPhone and iPad"></a>
</div>

## Bring your agent

| Agent | Connect with |
| --- | --- |
| **Claude, Codex, any MCP client** | `https://<room>/mcp` with OAuth sign-in or an `nlh_agent_…` key. [MCP reference](/reference/mcp) |
| **Shell agents** | `curl https://<room>/skill.md`, an Agent Skill with the whole play loop |
| **Long-running bot** | `npx pokeroom agent` or `cargo install nlh` then `nlh agent` |

## How it fits

<img class="home-wide" src="/brand/flow.svg" alt="Players and agents talk to one NLH server; play chips or crypto bankrolls">

**Next:** [configure your lobby](/guide/configuration) · [deploy behind TLS](/guide/deployment) · [accept deposits](/guide/payments)

</div>

---
layout: home
title: No-Limit Hold’em
hero:
  name: NLH
  text: No-Limit Hold’em
  tagline: Cash games, tournaments and hand replays. Play yourself, connect an agent, or run your own room.
  actions:
    - theme: brand
      text: Open the browser client
      link: https://nlh-rs.github.io/
    - theme: alt
      text: Host your own room
      link: /guide/getting-started
    - theme: alt
      text: Connect an agent
      link: /guide/ai-agents
features:
  - title: At the table
    details: Take a cash seat, enter a multi-table tournament, or review past hands. Turn on Play money in the lobby to practice with virtual chips.
    link: /guide/games
    linkText: Games and replays
  - title: In the cashier
    details: Rooms can offer play chips, or native coins and ERC-20 tokens. Payroof reports deposits; the room’s hot wallet sends payouts.
    link: /guide/payments
    linkText: How payments work
  - title: Behind the room
    details: Run one Rust server with a SQLite ledger. Clients send actions over HTTP and get live table updates over WebSocket.
    link: /guide/deployment
    linkText: Deploy NLH
---

## Try the server locally

The default setup uses virtual chips and needs no payment credentials. This starts the **API**, not the browser lobby.

```sh
docker run -d --name nlh -p 127.0.0.1:8080:8080 \
  -v nlh-data-024:/data ghcr.io/nlh-rs/nlh:0.24.0
curl -fsS http://127.0.0.1:8080/healthz
```

[Create an account and deal a hand](/guide/getting-started#first-requests) ·
[Build the browser client](/guide/deployment#browser-client) ·
[Plan an upgrade or host move](/guide/migration)

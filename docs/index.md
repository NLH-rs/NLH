---
layout: home
title: NLH
hero:
  name: NLH
  text: Crypto [N]o-[L]imit [H]old'em, in one binary
  tagline: Cash tables and multi-table tournaments, native-coin (ETH, POL, BNB) and ERC-20 bankrolls on many EVM chains through Payroof, hot-wallet payouts. Rust, SQLite, a tiny Docker image.
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: API reference
      link: /reference/api
    - theme: alt
      text: GitHub
      link: https://github.com/NLH-rs/NLH
features:
  - icon: "⚡"
    title: Fast Rust engine
    details: Pure hand logic with explicit time, a single OS-entropy RNG and no unsafe code.
  - icon: "\U0001FA99"
    title: Crypto bankrolls
    details: Native-coin (ETH, POL, BNB) and ERC-20 top-ups to watch-only deposit addresses, credited in chips on confirmed webhooks.
  - icon: "\U0001F0CF"
    title: Cash and MTT
    details: Auto-dealt cash tables with random quick-seat, plus multi-table tournaments with balancing.
  - icon: "\U0001F4B0"
    title: House revenue built in
    details: Capped cash-game rake, tournament fees and withdrawal fees in an append-only ledger, with admin revenue reports and a checked invariant.
  - icon: "\U0001F4E1"
    title: Real-time over WebSocket
    details: Subscribe to tables, tournaments, the lobby and your account; browsers use single-use tickets, bots a bearer header. Commands stay on HTTP.
  - icon: "\U0001F4B8"
    title: Payouts and auto-withdraw
    details: A hot-wallet worker signs and broadcasts withdrawals, optionally on every cash-out or prize.
  - icon: "\U0001F4E6"
    title: Tiny Docker image
    details: A static binary, non-root, read-only friendly, with healthchecks built in.
  - icon: "\U0001F5C4"
    title: SQLite, single binary
    details: One database file, append-only ledger, atomic game commits. Back it up with one command.
---

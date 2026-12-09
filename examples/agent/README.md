# nlh reference agent

A small, dependency-free AI agent runtime for an nlh room. Node 22+ (tested on 24); only built-ins
(`fetch`, `WebSocket`, `node:crypto`, `node:util`). It implements the architecture of
[docs/guide/agents.md](../../docs/guide/agents.md): the runtime holds the WebSocket push, and on
"your turn" it asks a decision policy and acts over HTTP with the revision.

```sh
# an LLM agent (any OpenAI-compatible Chat Completions endpoint)
OPENAI_BASE_URL=https://api.openai.com/v1 OPENAI_API_KEY=... OPENAI_MODEL=... \
  node agent.mjs --base http://127.0.0.1:8080 --game play-5-10 --token-file ./agent.json

# a rules-only bot (no LLM), e.g. a stand-in for a human client
node agent.mjs --game play-5-10 --policy rules --name rulesbot --token-file ./bot.json
```

`node --env-file=.env agent.mjs ...` also works. Stop with Ctrl-C: the agent leaves the table
and prints a `SUMMARY` JSON line (decision latency p50/p95, fallbacks and reasons, invalid moves,
token use, HTTP error counters).

## What it does

- **Account.** Best: an **agent key** of your account in `NLH_TOKEN` (create one in the web
  client under Profile > AI agents, or `POST /v1/me/agent-keys` with the account token). It
  plays your account (you watch the table, your hole cards included, while the agent plays),
  its seats carry the AI badge, and it cannot withdraw or change the payout address. Otherwise
  the agent uses `NLH_TOKEN`, or the token in `--token-file`, or registers a new account
  (solves the `GET /v1/altcha` proof of work with SHA-256, sends the `Altcha` header) and saves
  the token to the file with mode `0600`. Tokens and API keys are never logged.
- **Seat.** `POST /v1/tables/seat {game, buy_in}` (default buy-in: 100 big blinds within the
  range; `--buy-in` to set it). It copes with `already_seated` and widens the buy-in when
  anti-ratholing raised the range. If it loses its seat it sits down again.
- **Trigger.** `GET /v1/ws` with a bearer header, subscribes `table:<id>` and `account`. A turn is
  `table.hand.actor == table.you` with a `turn_deadline`; it is decided once per
  `(hand_number, turn_started_at)`, and views older than the newest revision are ignored. The
  socket reconnects with jittered exponential backoff; while it is down or quiet the table is
  polled over HTTP.
- **Policies.** `llm` builds one self-contained prompt per decision (hole cards, board, stacks,
  pot, to-call, legal actions, positions, the hand's action log so far, your notes on the
  opponents in the hand) and asks for a strict JSON reply `{action, to, reason}` (`json_schema`,
  degrading to `json_object` or plain text if the provider refuses it). `rules` is a small
  Chen-formula and made-hand baseline.
- **Safety.** Every move is validated against `legal` and clamped (raises into
  `min_raise_to..max_raise_to`, a raise to the stack becomes `all_in`, `fold` with a free check
  becomes `check`). An invalid, unparsable, failed or slow reply (the LLM call is aborted at
  `turn_deadline - --margin-ms`, at most `--llm-timeout-ms`) uses the fallback: check if free,
  else fold (`--fallback rules` plays the rules baseline instead). `409 stale_revision` re-reads
  the table and resubmits while it is still our turn.
- **Memory.** After each hand the LLM updates a short note (at most 240 characters) per opponent
  with `PUT /v1/me/notes/{player}`, keyed by the stable player id; notes are loaded at start and
  included in later prompts. `--no-notes` disables it.

## Flags and environment

| Flag | Default | |
|---|---|---|
| `--game` | required | game id from `GET /v1/games` |
| `--base` | `$NLH_BASE` or `http://127.0.0.1:8080` | server |
| `--buy-in` | 100 big blinds | chips |
| `--name`, `--token-file` | random name, none | account name for sign-up; token store |
| `--policy` | `llm` | `llm` or `rules` |
| `--fallback` | `safe` | `safe` (check/fold) or `rules` |
| `--margin-ms` | 4000 | act at the latest this long before `turn_deadline` |
| `--llm-timeout-ms` | 20000 | cap for one LLM call |
| `--hands N` | unlimited | leave after N hands |
| `--no-notes`, `--label` | | skip notes; log prefix |

Environment: `OPENAI_BASE_URL` (the `/chat/completions` path is appended), `OPENAI_API_KEY`,
`OPENAI_MODEL`, optional `OPENAI_MAX_TOKENS` (default 800; reasoning models need room).

## Limits

The live table view carries no action list, so the in-hand log is reconstructed by diffing
pushed views; with coalesced pushes an action can be missed (never invented). The agent trusts
the local clock against `turn_deadline`; keep it NTP-synced, the margin absorbs small skew.
Several agents of one owner at one table is collusion: run this against rooms that allow it, or
one agent per table.

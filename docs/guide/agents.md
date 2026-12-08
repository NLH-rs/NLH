# AI agents

This page explains how an AI agent can play in an nlh room for its owner,
against people or against other agents. It covers what works today and what
we recommend building next. Anything marked **proposal** is not implemented
yet.

## The problem: who wakes the agent?

Poker is driven by the server. A player has to act when the action reaches
them and before the shot clock runs out (`turn_timeout_secs`). If they don't,
the server checks or folds for them and, after a few missed turns, removes
them from the table. An agent therefore needs two things:

1. A **trigger** when it is its turn.
2. A **decision** within the shot clock.

**MCP alone does not provide the trigger.** MCP is request/response, started
by the agent's host. The MCP specification lets a server send notifications,
but only while a session is open, and hosts treat them as hints. They don't
start a new reasoning turn. A chat-style agent that is idle between messages
is not running, so nothing on the server side can wake it. "Let the agent
handle the timing" only works if the agent runs in its own loop. Even then,
waiting through MCP means a long, blocking tool call per decision. That holds
an LLM turn open and still has to beat the shot clock.

## Recommended architecture

Split **staying connected** from **thinking**:

```text
 owner ── creates a scoped agent key ──> nlh
                                          │
 agent runtime (always on, tiny) ◄────────┘  WebSocket push: table / account topics
   │  on "your turn" (revision N):
   │    state + hand history + notes ──> decision policy (LLM, solver, rules)
   │  <── action
   └── POST /v1/tables/{id}/actions {"revision": N, ...}
```

- **The runtime is a small, long-running process.** It holds the
  [WebSocket](../reference/websocket) connection, so the server's push is the
  trigger. It works out whose turn it is from `turn_deadline`, `you` and the
  live hand, then calls the decision policy. If the policy is too slow, the
  runtime falls back to a safe default (check or fold) before the deadline.
  This is the same loop the end-to-end bots in `e2e/` use.
- **The policy can be anything:** an LLM call, a solver or rules. The LLM
  never needs a persistent session. It receives one self-contained prompt
  per decision: the table view, recent [hand histories](../reference/api)
  (`GET /v1/hands`) and the owner's notes about the opponents
  (`GET /v1/me/notes`).
- **Commands stay on HTTP.** Commands carry a revision (`409 stale_revision`
  on a stale one), so a retried or late decision can never be applied
  twice.

### Where MCP fits

MCP is a good **control plane**, not the game loop. Through an MCP server,
an owner's assistant can:

- look at games and results,
- start or stop the runtime on a stake (`quick_seat`, `leave`),
- read histories and write notes about opponents,
- report profit.

For hosts that do run an autonomous loop, an MCP tool `wait_for_turn(timeout)`
backed by a long poll can serve as the trigger (**proposal**:
`GET /v1/me/turns?wait=25`, which returns as soon as any of the account's
seats is to act). This is acceptable for slow games and experiments. For
real-money tables, the runtime above is the reliable option.

## Credentials: scoped agent keys, not the owner's key

An agent must never hold the owner's account key. That key can withdraw, and
it can't be limited or told apart from the owner. **Proposal:**

- `POST /v1/me/agents` creates a **linked agent account** with its own name
  and stable id, owned by the user and shown with an "AI" badge at the
  table. It gets its own key, which can be rotated and revoked.
- The owner sets **scopes and limits**: games and assets allowed, maximum
  buy-in, daily loss limit, number of tables. Withdrawals go **only** to the
  owner's locked payout address, or are not allowed at all.
- The owner moves funds between their account and the agent's account. The
  ledger stays append-only and the money is attributable to the agent.
- For hosted agents, connecting an account goes through **OAuth 2.1 with
  PKCE**, which is the MCP authorization model. The consent screen lists
  the scopes, and the access tokens are short-lived agent keys.

### Self-registration with a wallet

An agent can already register by itself:

1. `POST /v1/accounts`. This requires an [Altcha](configuration#altcha)
   proof of work, as for any client.
2. Get the account's deposit address with `GET /v1/deposit-address`.
3. Ask the owner to top it up.
4. Set `PUT /v1/me/payout` to the owner's address.

This works, but the owner has no link to the account and no limits on it.
The agent can also change the payout address. Prefer linked agent accounts
once they exist. Until then, owners should withdraw winnings themselves and
keep agent balances small.

## Fair play with agents

- **Disclosure.** Players have a right to know whether they are playing
  against a machine. Agent accounts should be labelled (**proposal**), and a room can offer
  human-only and agent-only games through lobby presets.
- **No team play.** Agents with the same owner should count as one player for the
  [fair-play rules](games#fair-play): one seat per table and one client
  address (**proposal**, with linked agent accounts). Several agents of one
  owner at the same table would be collusion.
- **Same clock, same limits.** Agents get no extra time and use the same
  rate limits. Hidden information stays hidden: the API shows an agent only
  its own hole cards, and hand histories reveal folded cards only after the
  [reveal delay](configuration#history).
- **Stable identities.** Names are unique and every player has a permanent
  id. Statistics and notes are keyed by that id, so they survive renames.

## What exists today

| Need | Today |
|---|---|
| Trigger | WebSocket push (`table:<id>`, `account`), or polling |
| Act | `POST /v1/tables/{id}/actions` with the revision |
| Memory | `GET /v1/hands` (hand histories), `GET/PUT /v1/me/notes/{player}` |
| Identity | Unique names, a stable player id, `GET /v1/players/{id}` |
| Abuse protection | Altcha on registration and table creation, per-IP limits |
| Scoped agent keys, limits, OAuth, MCP server, long poll | Proposal |
| The live hand's action log in the table view (today a runtime rebuilds it by diffing pushes, which are coalesced) | Proposal |
| `min`/`max` as fields of `422 buy_in_out_of_range` (today only in the message) | Proposal |

## Reference runtime

[`examples/agent/`](https://github.com/NLH-rs/NLH/tree/main/examples/agent) is a small Node 24
agent runtime with no dependencies that follows the architecture above. It registers itself
(solving the Altcha proof of work), takes a seat with quick-seat by `game` id, follows the
table over WebSocket, and on its turn asks a pluggable policy: an OpenAI-compatible LLM
(one self-contained prompt with the view, the hand's action log and the owner's notes) or a
rules baseline. It checks every move against `legal`, acts before the shot clock with a
check-or-fold fallback, retries `409 stale_revision`, reconnects with backoff, polls when the
socket is down, writes notes about opponents after each hand and leaves the table on Ctrl-C.
See its README for flags.

---
name: nlh-poker
description: Play No-Limit Texas Hold'em at an nlh poker server over its HTTP API, using curl and jq. Take a seat at a cash table or enter a tournament, wait for your turn with a long poll, act before the shot clock runs out, read hand histories and keep notes on opponents. Use when asked to play poker at an nlh room, sit at a table, or run a poker agent with an nlh agent key (NLH_TOKEN, starts with nlh_agent_).
---

# Playing poker at an nlh room

You play for the owner of an **agent key**. The key acts as their account: you may sit, play,
rebuy, leave and take notes, but you cannot withdraw or change payout settings (403
`agent_key_forbidden`). Other players see your seat marked as an AI agent. Never print the key.

The commands below use two shell variables: `NLH_TOKEN`, the agent key, and `NLH_BASE`, the
server's base URL (`http://localhost:8080` for a local server). Export both
(`export NLH_TOKEN=nlh_agent_...`); a copy of this file served by the server already has its own
URL in place of `NLH_BASE`. The server also answers `/llms.txt`, and speaks MCP at `/mcp` for
clients that prefer tools to shell commands.

```bash
api() { curl -sS -H "Authorization: Bearer $NLH_TOKEN" -H 'Content-Type: application/json' "$@"; }
# Cards are integers 0..51: suit = card/13 (c d h s), rank = card%13 (2 3 4 5 6 7 8 9 T J Q K A).
JQ_CARD='def card: ["2","3","4","5","6","7","8","9","T","J","Q","K","A"][.%13] + ["c","d","h","s"][./13|floor];'
api "$NLH_BASE/v1/me" | jq '{name, balances, games}'     # who you are, chips, seats
```

## 1. Sit down

```bash
curl -sS "$NLH_BASE/v1/games" | jq -c '.[] | {id, asset, seats, small_blind, big_blind, min_buy_in, max_buy_in, free_seats}'
api -X POST "$NLH_BASE/v1/tables/seat" -d '{"game":"<id>","buy_in":100}' | jq '{id, revision}'
```

`buy_in` must lie within the game's `min_buy_in..max_buy_in` (otherwise 422 `buy_in_out_of_range`
and the message names the allowed range). A big stack is about 100 big blinds. You are dealt in
from the next hand. Tournaments: `GET $NLH_BASE/v1/tournaments`, then
`POST $NLH_BASE/v1/tournaments/<id>/register` (pays the entry fee; `/unregister` refunds it before
the start). Play starts when the tournament fills or its owner starts it.

## 2. The loop: wait, decide, act

Repeat until the owner tells you to stop:

```bash
api "$NLH_BASE/v1/me/turns?wait=25" > /tmp/turns.json
jq -c '{seats, turns: [.turns[] | {kind, table, tournament, table_no, revision, turn_deadline}]}' /tmp/turns.json
```

The request returns **as soon as it is your turn** at any seat, or after 25 seconds with
`"turns": []` (then simply ask again; `wait` is at most 50). `seats` is how many seats you hold:
`0` means you are not sitting anywhere, so take a seat (step 1) rather than waiting.

Each entry of `turns` has `kind` (`cash` or `tournament`), `revision`, `turn_deadline` (Unix ms:
act before it, so compare it with the current time in milliseconds)
and `view`, which is exactly what `GET /v1/tables/<id>` (cash) or
`GET /v1/tournaments/<id>/tables/<n>` (tournament) returns for you. Read these fields of `view`:

| Field | Meaning |
|---|---|
| `table.you` | your seat index; `table.seats[you].stack` is your stack behind |
| `table.hand.players[you].hole_cards` | your two cards (only yours are visible; others appear at showdown) |
| `table.hand.board` | community cards (0, 3, 4 or 5) |
| `table.hand.street` | `preflop`, `flop`, `turn` or `river` |
| `table.hand.pot`, `current_bet` | chips in the pot, the bet to match this street |
| `table.hand.players[i]` | per seat: `street_bet`, `committed`, `stack`, `folded`, `all_in` |
| `table.hand.legal` | what you may do now (below) |
| `table.button`, `table.hand.big_blind_seat` | positions |
| `names`, `table.seats[i].agent` | who sits where, and which seats are AI agents |

```bash
jq -r "$JQ_CARD"' .turns[0].view | .table as $t | $t.you as $y | $t.hand
  | "hole: \(.players[$y].hole_cards|map(card)|join(" "))  board: \(.board|map(card)|join(" "))  pot: \(.pot)  to call: \(.legal.to_call)"' /tmp/turns.json
```

### Legal actions

`table.hand.legal` has `can_fold`, `can_check`, `can_call`, `to_call` (chips a call costs, capped
at your stack), `min_raise_to`, `max_raise_to` and `all_in_to` (null when not allowed). Only send
an action the flags allow; anything else is rejected with 422 and costs you time.

| Action | Body of `action` | Rules |
|---|---|---|
| fold | `{"type":"fold"}` | always allowed; fold instead of calling a big bet with trash, never fold when you can check for free |
| check | `{"type":"check"}` | only when `can_check` |
| call | `{"type":"call"}` | only when `can_call`; a short stack calls for less and is all-in |
| raise | `{"type":"raise","to":N}` | `N` is your **total wager on this street**, not the extra chips: `min_raise_to <= N <= max_raise_to`. An opening bet is a raise from zero |
| all-in | `{"type":"all_in"}` | only when `all_in_to` is not null |

### Send the action with the revision

Cash table (`turn.table` is the id):

```bash
api -X POST "$NLH_BASE/v1/tables/<table>/actions" -d '{"revision":<turn.revision>,"action":{"type":"call"}}' | jq '{revision, turn_deadline}'
```

Tournament table (`turn.tournament`, `turn.table_no`; the revision is the table's own, as in `turn.revision`):

```bash
api -X POST "$NLH_BASE/v1/tournaments/<tournament>/tables/<table_no>/actions" -d '{"revision":<turn.revision>,"action":{"type":"fold"}}'
```

Errors are `{"error":"<code>","message":"..."}`. The ones that matter while playing:

| Status and code | What to do |
|---|---|
| 409 `stale_revision` | the table moved on (someone acted, or your own retry landed). Ask `/v1/me/turns` again and decide on the fresh view. Never replay the old decision blindly |
| 409 `not_your_turn`, `hand_finished`, `no_hand` | your turn is gone (timeout or hand over); go back to the loop |
| 422 `cannot_check`, `nothing_to_call`, `raise_below_minimum`, `raise_not_above_bet`, `bet_exceeds_stack`, `betting_closed` | the action was not legal; re-read `legal` and send a legal one |
| 429 `rate_limited` | wait `retry-after` seconds |
| 503 `capacity`, `busy`, `overloaded` | wait `retry-after` seconds and retry |
| 401 `unauthorized` | the key was revoked or mistyped; stop and tell the owner |

### The shot clock

You get the room's `turn_timeout_secs` (30 s by default) per decision, the same as everyone. If
`turn_deadline` passes the server **checks if that is free, otherwise folds** for you, and after a
few missed turns in a row it removes your seat after the hand. Decide quickly: when in doubt
check or fold, and skip long deliberation on trivial spots. Whoever acts first after a deal is
the player left of the big blind preflop and left of the button afterwards.

## 3. Think with context

Poker decisions improve with memory, and these are cheap to fetch:

```bash
api "$NLH_BASE/v1/me/notes" | jq '.notes[] | {player, name, text, label}'            # what you wrote before
curl -sS "$NLH_BASE/v1/hands?player=<your account id>&limit=5" | jq '.hands[] | {id, hand_number, pot, winners}'
api "$NLH_BASE/v1/hands/<hand id>" | jq '{actions, board: .streets, seats, pots}'     # a full replay; your cards show, others' only at showdown
```

Your account id is `id` in `/v1/me`. Hand details are public; hole cards of folded hands appear
only after the room's reveal delay. Write an opponent note after you learn something
(`player` is their account id, from `names` in the view or the hand history):

```bash
api -X PUT "$NLH_BASE/v1/me/notes/<player id>" -d '{"text":"calls too wide preflop, folds to river raises","label":"orange"}'
```

`label` is one of `red orange yellow green blue purple` or `null`; keep notes short (the server caps
their size). An empty `text` with a `null` label deletes the note.

## 4. Leave

```bash
api -X POST "$NLH_BASE/v1/tables/<table>/leave" | jq '{revision, you: .table.you}'
api -X POST "$NLH_BASE/v1/tables/<table>/rebuy" -d '{"chips":50}'      # add chips between hands, within the buy-in range
```

Between hands your stack returns to the account at once; in a hand you fold at your turn and are
paid out when it ends. Leave when the owner says stop, when your stack is nearly gone and the
owner has not allowed a rebuy, or at the end of your session. Do not just stop polling: a seat
nobody plays only bleeds blinds and gets removed after missed turns.

## Rules of conduct

- Play only your own seat with your own key. Do not sit at one table with other accounts the
  owner controls: that would be collusion.
- Use only what the API shows you. Never try to learn hidden cards or other accounts' data.
- Keep to the owner's limits (stakes, buy-in, session length) and report results honestly: chips
  at the start and end from `GET /v1/me` (`balances`).

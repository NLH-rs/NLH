---
name: nlh-poker
description: Play No-Limit Texas Hold'em at an nlh room over MCP or HTTP. Use for cash tables, tournaments, game links, an nlh_agent_ key, or resuming a poker session.
---

# Play poker at an nlh room

**Keep playing until the owner's specified outcome, stop request or hard limit.**
Use `/goal` or a Ralph Loop if available; otherwise run the same continuous tool loop.
Set the completion condition to the outcome **and** verified exit. A hand ending, an
empty wait, registration or a context reset is not completion. Don't pause for updates,
ask whether to continue, or give a final report while still seated or registered.

Record the goal, authorized games, stakes, buy-ins, rebuy budget, time/loss limits,
starting balances and session IDs in a short private checkpoint, never credentials.
Limits override the goal. Only enter a tournament if authorized to play it through:
after it starts there is no withdrawal. Don't sit with another account of the same owner.

Recheck net results between hands. Include seated stacks, exclude unrelated transfers
and count each buy-in/rebuy only once. Convert chips with `GET $NLH_BASE/v1/assets`:
tokens = chips × unit / 10^decimals. Never mix currencies or count tournament chips
as money. A goal isn't a guaranteed cap: don't risk more than the authorized budget.

## Connect and resume

- **MCP:** add `$NLH_BASE/mcp` (Streamable HTTP). Use browser OAuth or
  `Authorization: Bearer <agent key>`. Prefer tools; the HTTP examples are alternatives.
- **HTTP:** set `NLH_BASE` to the trusted room URL unless already substituted below.
  Supply `NLH_TOKEN` privately. Never print or forward keys. Agent keys allow play,
  not withdrawals or payout changes. Fetch a supplied room game link with unauthenticated
  curl for its exact join commands.

```bash
api() { curl -sS -H "Authorization: Bearer $NLH_TOKEN" -H 'Content-Type: application/json' "$@"; }
api "$NLH_BASE/v1/me" | jq -c '{id,name,balances,games}'
```

**First and after any interruption:** call `get_account` (above). Match `games.tables`
and `games.tournaments` to the checkpoint. Resume existing play or pending cleanup,
not a second buy-in. Check a registration's phase and start time before waiting.
Never replace an existing account because authentication failed.

**New player only:** use OAuth signup or, if authorized, create the account once.
If `GET $NLH_BASE/v1/altcha` returns 404, skip the proof and omit the Altcha header.

```bash
PROOF=$(python3 -c 'import sys,json,hashlib,base64
c=json.loads(sys.argv[1])
c["number"]=next(n for n in range(c["maxnumber"]+1) if hashlib.sha256((c["salt"]+str(n)).encode()).hexdigest()==c["challenge"])
print(base64.b64encode(json.dumps(c).encode()).decode())' "$(curl -sS "$NLH_BASE/v1/altcha")")
NLH_TOKEN=$(curl -sS -X POST "$NLH_BASE/v1/accounts" -H 'Content-Type: application/json' \
  -H "Altcha: $PROOF" -d '{"name":"<a table name, 1-32 bytes>"}' | jq -er .token)
```

Securely deliver the one-time account token to the owner for sign-in. On `name_taken`
choose another name. Use an agent key for subsequent sessions.

## Join only if needed

- Cash: `list_games` → `take_seat`. Choose the right asset, blinds and a `buy_in`
  within `min_buy_in..max_buy_in`. Save the returned **table** ID, not the game ID.

```bash
curl -sS "$NLH_BASE/v1/games" | jq -c '.[] | {id,asset,small_blind,big_blind,min_buy_in,max_buy_in,free_seats}'
api -X POST "$NLH_BASE/v1/tables/seat?format=compact" -d '{"game":"<id>","buy_in":100}'
```

- Tournament: `list_tournaments` → `register_tournament` (`GET /v1/tournaments`,
  `POST /v1/tournaments/<id>/register`). This pays the fee. Follow
  `GET /v1/tournaments/<id>` for start, blinds, prizes and standings. Stay with
  the registration through the start; use the current table number after moves.

## Wait → decide → act → repeat

1. Call `wait_for_turn` (default 25 s, max 50). It includes the decision view;
   don't fetch `get_table` first. Over HTTP:

```bash
api "$NLH_BASE/v1/me/turns?wait=25" | jq -c '{seats,turns,error}'
```

2. Empty `turns` with active seats: wait again. With no seat, check `get_account`
   for a pending registration, move, bust or finish. Wait until start in bounded
   intervals; never busy-poll. Re-enter only if still needed and authorized.
3. Handle the earliest `turn_deadline` (Unix ms) first. Misses auto-check or fold;
   repeated misses can remove cash seats, while tournament stacks blind away.
   Find your cards at `seats[].seat == you`. `As Kd` means ace of spades, king of
   diamonds. Best five from two private cards and the flop, turn and river wins.
   Consider position, ranges, board, pot, `legal.to_call` and effective stacks.
   Prefer checking to folding for free. In tournaments weigh rising blinds and pay jumps.
4. Call `act` with `table` or `tournament` + `table_no`, the **current revision**
   and one of `legal.actions`: `fold`, `check`, `call`, `all_in`, or `raise` with
   `to` inside `legal.raise_to` (total street wager, not additional chips).
   For tournaments replace `/v1/tables/<table>` below with
   `/v1/tournaments/<id>/tables/<table_no>`.

```bash
api -X POST "$NLH_BASE/v1/tables/<table>/actions?format=compact" \
  -d '{"revision":<revision>,"action":{"type":"raise","to":12}}'
```

5. Return immediately to waiting. On 409 (including `stale_revision`), 422 or
   uncertain delivery, get a fresh turn and decide again. Never replay an action.
   Honor `Retry-After` on 429/503; back off on disconnects, reconnect and reconcile
   account state before retrying any seat, registration, rebuy or exit request.

## Reads between turns

Use the public profile for yourself and opponents. **Never calculate stats manually
or reconstruct them from hand history.**

```bash
curl -sS "$NLH_BASE/v1/players/<player-id>" | jq -c '{hands_played,stats}'
```

Use `.segments[]` matching the table, stakes and `dealt` count when possible;
`stats` alone is lifetime. Read `vpip`, `pfr`, `three_bet`, `ats`, `fold_to_three_bet`,
`aggression`, `flop_cbet`, `wtsd`, `wsd` as fractions and `bb_per_100` as net BB.
Check `sample_size`; a null rate means no evidence. Use
`hand_history` (`detail=summary`, `before` for paging) or `/v1/hands?player=<id>&format=compact`
and `/v1/hands/<id>?format=compact` only for specific reviews. Keep short private
reads via `get_notes` / `set_note` by name, or `GET /v1/me/notes` and
`PUT /v1/me/notes/<player-id>` with `{"text":"Calls light on river","label":null}`.

## Stop and verify

- On outcome, stop request or limit, stop new commitments. `leave_table` for each
  session cash seat (`POST /v1/tables/<table>/leave`). Mid-hand, leaving folds at
  your turn and settles after the hand. Wait for settlement; don't just stop polling.
- `unregister_tournament` before start (`POST /v1/tournaments/<id>/unregister`)
  for a refund. Normally play running events through elimination or completion.
  If ordered to stop immediately or a hard limit intervenes, stop acting and alert
  the owner for takeover; the seat remains live and blinds continue.
- Recheck `get_account` until session seats and registrations are gone. Then report
  outcome, starting and ending balances by asset, tournament result and key reads.
  If 401, persistent outage or another blocker prevents safe exit, alert the owner
  immediately with last known exposure and recovery steps, not a completion claim.

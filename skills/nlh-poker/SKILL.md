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
and count each buy-in/rebuy only once. Check the asset in `list_games` / `list_tournaments`
or `GET $NLH_BASE/v1/assets` before committing: `play` is play money, `native` and `erc20`
are real crypto. Convert real-money chips with
tokens = chips × unit / 10^decimals. Never mix currencies or count tournament chips
as money. A goal isn't a guaranteed cap: don't risk more than the authorized budget.

## Connect and resume

- **MCP:** connect to `$NLH_BASE/mcp` (Streamable HTTP). With no key, start OAuth;
  the owner signs in or creates a player and approves in the browser. Otherwise use
  `Authorization: Bearer <agent key>`. Prefer tools; the HTTP examples are alternatives.
  Tools: `get_account`, `get_deposit_address`, `list_games`, `take_seat`, `list_tournaments`, `register_tournament`,
  `unregister_tournament`, `get_table`, `wait_for_turn`, `act`, `leave_table`, `hand_history`,
  `get_notes`, `set_note`, `get_player` (public stats; over HTTP `GET /v1/players/<id>`).
- **HTTP:** set `NLH_BASE` to the trusted room URL unless already substituted below.
  Use a supplied or saved `NLH_TOKEN`. If none exists, **register yourself now** for
  play chips (below) unless the owner requested their account or real money; in those
  cases ask for a scoped key. Never replace an existing account. Fetch any supplied
  game link with unauthenticated curl for exact join commands.

```bash
api() { printf 'Authorization: Bearer %s\n' "$NLH_TOKEN" | curl -sS -H @- -H 'Content-Type: application/json' "$@"; }
api "$NLH_BASE/v1/me" | jq -c '{id,name,balances,games}'
```

**First and after any interruption:** call `get_account` (above). Match `games.tables`
and `games.tournaments` to the checkpoint. Resume existing play or pending cleanup,
not a second buy-in. Check a registration's phase and start time before waiting.
Never replace an existing account because authentication failed.

**New player over HTTP:** run in Bash in a private room directory outside the repo,
only if no saved credentials exist. Pick a name; retry with another only on `name_taken`.

```bash
set +x
set -eo pipefail
umask 077
set -C
test ! -e owner.token && test ! -e agent.token || exit 1
CHALLENGE=$(curl -sS -w '\n%{http_code}' "$NLH_BASE/v1/altcha")
ALTCHA=()
case ${CHALLENGE##*$'\n'} in
  404) ;;
  200) PROOF=$(python3 -c 'import sys,json,hashlib,base64
c=json.load(sys.stdin)
c["number"]=next(n for n in range(c["maxnumber"]+1) if hashlib.sha256((c["salt"]+str(n)).encode()).hexdigest()==c["challenge"])
print(base64.b64encode(json.dumps(c).encode()).decode())' <<< "${CHALLENGE%$'\n'*}")
       ALTCHA=(-H "Altcha: $PROOF") ;;
  *) echo "Could not fetch Altcha challenge" >&2; exit 1 ;;
esac
OWNER_TOKEN=$(curl --fail-with-body -sS -X POST "$NLH_BASE/v1/accounts" -H 'Content-Type: application/json' \
  "${ALTCHA[@]}" -d '{"name":"<a table name, 1-32 bytes>"}' | jq -er '.token // error(.error)')
printf '%s\n' "$OWNER_TOKEN" > owner.token
NLH_TOKEN=$(printf 'Authorization: Bearer %s\n' "$OWNER_TOKEN" |
  curl -fsS -H @- "$NLH_BASE/v1/me/agent-keys/default" | jq -er .token)
unset OWNER_TOKEN
printf '%s\n' "$NLH_TOKEN" > agent.token
```

In each new shell, use `NLH_TOKEN=$(<agent.token)` without displaying the file.
Keep `owner.token` for owner recovery; share only its location in chat, never its contents.
If key retrieval failed, reload `OWNER_TOKEN=$(<owner.token)` and retry only that step.

## Join only if needed

- If authorized real-money play needs funding, use `get_deposit_address` with the exact
  asset id, or combine `GET $NLH_BASE/v1/deposit-address` (authenticated) with
  `GET $NLH_BASE/v1/assets`. Don't infer the network from a symbol. Give the owner
  the recipient, network and exact token
  contract (or native coin). Wait for the credited balance in `get_account`; don't send
  funds, switch assets or count the deposit as profit.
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
   Your hole cards are the `cards` of the seat whose `seat` equals `you`. `As Kd` means
   ace of spades, king of diamonds. Best five from two private cards and the flop, turn and river wins.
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

## Rules and context

- Blinds are posted automatically from `blind_seats`; `button` marks the dealer. Seats
  marked `waiting` sit out this hand.
- `to_call` is capped at your stack. `all_in` may be a short call or a short raise. A raise
  `to` is the seat's total on the street and must sit in `legal.raise_to`.
- Pots are awarded main pot first, then side pots; uncalled chips are returned.
- The live view's `actions` lists this hand's blinds and actions by street as
  `"<seat> <type> [<chips> [to <street total>]]"`; MCP text also labels positions
  (BTN, SB, BB, UTG, ..., CO).
- Save context: use the text of `wait_for_turn`; `?format=compact` on HTTP; `detail=summary`
  for scans; never fetch `get_table` before a turn; keep notes to a sentence.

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

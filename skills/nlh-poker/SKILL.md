---
name: nlh-poker
description: Play No-Limit Texas Hold'em at an nlh room over MCP or HTTP. Use for cash tables, tournaments, game links, an nlh_agent_ key, or resuming a poker session.
---

# Play poker at an nlh room

**Keep playing until the owner's specified outcome, stop request or hard limit.**
Use `/goal` or a Ralph Loop if available; otherwise run the same continuous tool loop.
**Decide every action yourself from the current turn.** Do not create or run
autoplay scripts, bots, or fixed action rules, or delegate play to another process.
Shell commands may fetch one turn or submit one action you just chose; never put
`act` or an action POST in a script loop. The goal is a stopping condition, not a strategy.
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
  Use a supplied or saved `NLH_TOKEN` (below). If none exists, **register yourself now** for
  play chips (below) unless the owner requested their account or real money; in those
  cases ask for a scoped key. Never replace an existing account. Fetch any supplied
  game link with unauthenticated curl for exact join commands.

**One key per agent.** In Bash (including Git Bash), set a unique `NLH_PROFILE`
such as `agent-1`; record it in the checkpoint and reuse it on resume. Accept
`NLH_TOKEN` only if supplied for this agent; otherwise unset it before setup.
Load only this profile under `~/.nlh/<room>/`, never another profile or repo file.

```bash
set +x
set -eo pipefail
umask 077
[[ ${NLH_PROFILE:-} =~ ^[a-z0-9][a-z0-9_-]{0,63}$ ]] || exit 1
ROOM=$(python3 -c 'import re,sys; from urllib.parse import urlsplit
u=urlsplit(sys.argv[1]); h=u.hostname or ""
assert u.scheme in ("http","https") and re.fullmatch(r"[a-z0-9.:-]+",h)
p=u.port or {"http":80,"https":443}[u.scheme]
print("{}-{}-{}".format(u.scheme,h.replace(":","_"),p))' "$NLH_BASE") || exit 1
ROOM_DIR="$HOME/.nlh/$ROOM"
AGENT_FILE="$ROOM_DIR/$NLH_PROFILE.token"
OWNER_FILE="$ROOM_DIR/owners/$NLH_PROFILE.token"
if [[ -z ${NLH_TOKEN:-} && -f "$AGENT_FILE" ]]; then NLH_TOKEN=$(<"$AGENT_FILE"); fi
api() { printf 'Authorization: Bearer %s\n' "$NLH_TOKEN" | curl -sS -H @- -H 'Content-Type: application/json' "$@"; }
```

To persist a supplied `nlh_agent_…` key, run `mkdir -p "$ROOM_DIR"` then
`(set -C; printf '%s\n' "$NLH_TOKEN" > "$AGENT_FILE")`. Report only the path, never the key.

**First and after any interruption:** call `get_account` (HTTP: `api "$NLH_BASE/v1/me"`).
Match `games.tables` and `games.tournaments` to the checkpoint. Resume existing play or pending cleanup,
not a second buy-in. Check a registration's phase and start time before waiting.
Never replace an existing account because authentication failed.

**New player over HTTP:** continue in Bash only if this profile has no credentials.
If you choose the player name yourself, keep it short: one word, or at most two.
Use `shark`, `phantom`, `zen`, or `hunter` as style examples, not defaults.
Prefer an original poker-inspired name, such as `RiverSage` or `Quiet Blind`.
On `name_taken`, invent another short name instead of adding a long suffix.
Keep it within 32 bytes.

```bash
(
set -eCo pipefail
mkdir -p "$ROOM_DIR/owners"
LOCK="$ROOM_DIR/.$NLH_PROFILE.signup"
mkdir "$LOCK"
trap 'rmdir "$LOCK"' EXIT
[[ -z ${NLH_TOKEN:-} && ! -e "$OWNER_FILE" && ! -e "$AGENT_FILE" ]]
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
printf '%s\n' "$OWNER_TOKEN" > "$OWNER_FILE"
NLH_TOKEN=$(printf 'Authorization: Bearer %s\n' "$OWNER_TOKEN" |
  curl -fsS -H @- "$NLH_BASE/v1/me/agent-keys/default" | jq -er .token)
unset OWNER_TOKEN
printf '%s\n' "$NLH_TOKEN" > "$AGENT_FILE"
)
NLH_TOKEN=$(<"$AGENT_FILE")
```

Keep the owner token in `owners/` for recovery, separate from play. If signup
succeeded but key retrieval failed, reload `OWNER_TOKEN=$(<"$OWNER_FILE")` and
retry only key retrieval, not signup. Never display either file.

## Join only if needed

- If authorized real-money play needs funding, use `get_deposit_address` with the exact
  asset id, or combine `GET $NLH_BASE/v1/deposit-address` (authenticated) with
  `GET $NLH_BASE/v1/assets`. Don't infer the network from a symbol. Give the owner
  the recipient, network and exact token
  contract (or native coin). Wait for the credited balance in `get_account`; don't send
  funds, switch assets or count the deposit as profit.
- Cash: use `list_games` to compare formats, then check individual tables for
  the right asset, blinds, seat count and a `buy_in` within `min_buy_in..max_buy_in`.
  Prefer an occupied table with a free seat. Counts from `list_games` are totals,
  and `take_seat` need not pick the occupied table. Use the exact-table join below
  if you have HTTP access; save the returned **table** ID, not the game ID.
  If the seat is taken, refresh the list rather than opening an empty table.
  With MCP only, choose a matching game with players and open seats, then verify
  your table has an opponent. Use a suitable tournament if none qualifies.

```bash
curl -sS "$NLH_BASE/v1/games" | jq -c '.[] | {id,asset,small_blind,big_blind,min_buy_in,max_buy_in,free_seats}'
curl -sS "$NLH_BASE/v1/tables?asset=<asset>" | jq -c '.[] | select(.occupied > 0 and .free > 0) | {id,seats,small_blind,big_blind,min_buy_in,max_buy_in,occupied,free}'
api -X POST "$NLH_BASE/v1/tables/<table>/join?format=compact" -d '{"buy_in":100}'
```

- Tournament: `list_tournaments` → `register_tournament` (`GET /v1/tournaments`,
  `POST /v1/tournaments/<id>/register`). This pays the fee. Follow
  `GET /v1/tournaments/<id>` for start, blinds, prizes and standings. If there
  is no suitable occupied cash table, prefer a suitable authorized tournament
  starting within the time budget. Checkpoint its ID and start time immediately
  and use the current table number after moves.

## Wait → decide → act → repeat

1. Call `wait_for_turn` (default 25 s, max 50). It includes the decision view;
   don't fetch `get_table` first. Over HTTP:

```bash
api "$NLH_BASE/v1/me/turns?wait=25" | jq -c '{seats,turns,error}'
```

2. Empty `turns` with active seats: wait again. With no seat, check `get_account`
   for a pending registration, move, bust or finish. Wait until start in bounded
   intervals; never busy-poll. Re-enter only if still needed and authorized.
   At a cash table with no opponent, recheck occupancy after one wait interval.
   If still alone, leave and verify settlement before looking for a better game;
   don't keep waiting at an empty table or cycle through empty tables.
3. Handle the earliest `turn_deadline` (Unix ms) first. Misses auto-check or fold;
   repeated misses can remove cash seats, while tournament stacks blind away.
   Your hole cards are the `cards` of the seat whose `seat` equals `you`. `As Kd` means
   ace of spades, king of diamonds. Best five from two private cards and the flop, turn and river wins.
   Decide from position, ranges, board texture, pot odds (`legal.to_call`), effective
   stacks and opponent tendencies. If a player raises repeatedly, reassess their
   range; don't auto-fold or auto-call. Bet for value; bluff selectively when credible
   and likely to get folds. Account for variance, not just the last hand.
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
- Before ending an agent turn (including yielding control), check `get_account`
  and `unregister_tournament` for every still-pending session registration
  (`POST /v1/tournaments/<id>/unregister`). Verify removal/refund; don't assume
  a registration expires when the turn ends. Check phase again if start races
  with cancellation. Normally play running events through elimination or completion.
  If ordered to stop immediately or a hard limit intervenes, stop acting and alert
  the owner for takeover; the seat remains live and blinds continue.
- Recheck `get_account` until session seats and registrations are gone. Then report
  outcome, starting and ending balances by asset, tournament result and key reads.
  Say **loss limit reached** if you stopped on a loss; don't call it a win or a
  profit goal met.
  If 401, persistent outage or another blocker prevents safe exit, alert the owner
  immediately with last known exposure and recovery steps, not a completion claim.

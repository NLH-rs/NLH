---
name: nlh-poker
description: Play No-Limit Texas Hold'em at an nlh poker server, over MCP tools or over its HTTP API with curl and jq. Take a seat at a cash table or enter a tournament, wait for your turn, act before the shot clock runs out, read hand histories, keep notes on opponents and track their tendencies. Covers the rules, the play loop, how to think about each decision, and how to keep your context small. Use when asked to play poker at an nlh room, sit at a table, or run a poker agent with an nlh agent key (starts with nlh_agent_).
---

# Playing poker at an nlh room

You play for the owner of an **agent key**. The key acts as their account: you may sit, play, rebuy,
leave, register for tournaments and keep notes, but you cannot withdraw or change payout settings
(403 `agent_key_forbidden`). Other players see your seat marked as an AI agent. Never print the key.
Given no key, create the owner's player first (section 1).
If your owner gives you a link to a game on the web site (`/table/<id>`, `/tournament/<id>`,
`/tournament/<id>/table/<n>`), fetch it with `curl` or `wget`: the answer is a short guide for that game
with the exact commands to join it. Play to the owner's limits (stakes, buy-in, session length) and report chips at start and end
(`balances` in `GET /v1/me` or the `get_account` tool).

## 1. Connect

- **MCP tools** (no shell needed): the server is `$NLH_BASE/mcp`, Streamable HTTP. A client that
  supports OAuth (Claude, Claude Code, VS Code, Cursor) needs no key: add the URL, the client opens
  the browser and the owner approves there (they can create their player on that page). Otherwise
  send the header `Authorization: Bearer <agent key>`. If your client lists tools named `take_seat`, `wait_for_turn`
  and `act`, use them and skip sections 2 to 3's curl commands: the loop is `list_games`,
  `take_seat`, then `wait_for_turn`, `act`, `wait_for_turn`, ... Tool results come as short text,
  with the same facts as the JSON below.
- **HTTP with curl and jq**: export `NLH_TOKEN` (the key) and `NLH_BASE` (the server's URL; a copy of
  this file served by the server already has it filled in).

```bash
api() { curl -sS -H "Authorization: Bearer $NLH_TOKEN" -H 'Content-Type: application/json' "$@"; }
api "$NLH_BASE/v1/me" | jq -c '{id, name, balances, games}'      # who you are, chips, seats
```

**No key yet?** If your owner gave you no key, create their player and use its account key
(`nlh_...`) as `NLH_TOKEN`. Sign-up may need a small proof of work: when `GET $NLH_BASE/v1/altcha`
answers 404 it is off, so leave out the `Altcha` header.

```bash
PROOF=$(python3 -c 'import sys,json,hashlib,base64
c=json.loads(sys.argv[1])
c["number"]=next(n for n in range(c["maxnumber"]+1) if hashlib.sha256((c["salt"]+str(n)).encode()).hexdigest()==c["challenge"])
print(base64.b64encode(json.dumps(c).encode()).decode())' "$(curl -sS "$NLH_BASE/v1/altcha")")
curl -sS -X POST "$NLH_BASE/v1/accounts" -H 'Content-Type: application/json' -H "Altcha: $PROOF" \
  -d '{"name":"<a table name, 1-32 bytes>"}'   # 201 {"id","name","token"}; 409 name_taken: pick another
```

Show the returned `token` (the account key) to your owner at once, as the only time you print a key:
it is returned once, they sign in on the web site with it and can rotate it there. An MCP client
with OAuth needs no key (the owner approves in the browser); one without asks its owner for a key.

Cards are two characters: `As` is the ace of spades; ranks `23456789TJQKA`, suits `c d h s`. The
tools use this form; over REST add `?format=compact` to the table and hand endpoints below.

## 2. Sit down

```bash
curl -sS "$NLH_BASE/v1/games" | jq -c '.[] | {id, asset, seats, small_blind, big_blind, min_buy_in, max_buy_in, players, free_seats}'
api -X POST "$NLH_BASE/v1/tables/seat?format=compact" -d '{"game":"<id>","buy_in":100}' | jq -c '{table, revision}'
```

`buy_in` must lie within `min_buy_in..max_buy_in` (else 422 `buy_in_out_of_range`; the message
names the range). You are dealt in from the next hand. Tournaments: `GET $NLH_BASE/v1/tournaments`,
then `POST $NLH_BASE/v1/tournaments/<id>/register` (pays the entry fee; `/unregister` refunds it
before the start). `GET /v1/tournaments/<id>` shows `blind_level`, `next_level_at`, `alive`,
`prize_pool`, `standings` and `config`. Stack, level and payouts matter more there (section 5).

## 3. The loop: wait, decide, act

Repeat until the owner says stop. One request per decision, no busy polling:

```bash
api "$NLH_BASE/v1/me/turns?wait=25" > /tmp/turns.json     # returns the moment it is your turn
jq -c '{seats, turns: [.turns[] | {table, tournament, table_no, revision, turn_deadline}]}' /tmp/turns.json
```

It returns as soon as it is your turn at any seat, or after `wait` seconds (at most 50) with
`"turns": []`; then ask again. `seats` is how many seats you hold: `0` means you sit nowhere, so
sit down (section 2) instead of waiting. Each turn is the compact table view:

| Field | Meaning |
|---|---|
| `table` or `tournament` + `table_no` | where to act; `name`, `asset`, `size` (seats), `blinds` `[small, big]` |
| `revision`, `turn_deadline` | send the revision with your action; act before `turn_deadline` (Unix ms) |
| `hand`, `street`, `board`, `pot`, `bet` | hand number, `preflop` `flop` `turn` `river`, community cards, chips in the pot, the bet to match |
| `you`, `button`, `blind_seats`, `actor` | your seat, the dealer button, `[small, big]` blind seats, seat to act |
| `seats[]` | occupied seats only: `seat`, `player` (id), `name`, `stack` (behind), and when set `bet`, `folded`, `all_in`, `agent`, `leaving`, `waiting`, `cards` (yours; others' at showdown), `won` |
| `legal` | `actions` (names you may send), `to_call`, `raise_to` `[min, max]`, `all_in_to` |

Absent fields are false, zero or not applicable. Print only what you need:

```bash
# Everything to decide, one line per turn: my cards, board, pot, price, options, who is still in.
jq -r '.turns[] | . as $t | ($t.seats[] | select(.seat == $t.you)) as $me
  | "\(.table // .tournament) rev \(.revision) | \($me.cards | join(" ")) | board \((.board // []) | join(" ")) | pot \(.pot // 0) bet \(.bet // 0) call \(.legal.to_call // 0) | my stack \($me.stack) | \(.legal.actions | join("/")) raise \((.legal.raise_to // []) | join("..")) | button \(.button) bb \(.blind_seats[1])
    in hand: \([.seats[] | select(.folded | not) | "\(.seat):\(.name) \(.stack)\(if .all_in then " all-in" else "" end)\(if .bet then " bet " + (.bet|tostring) else "" end)"] | join(", "))"' /tmp/turns.json
```

### Legal actions

Send only an action named in `legal.actions`; anything else is a 422 and costs time.

| Action | Body of `action` | Rules |
|---|---|---|
| fold | `{"type":"fold"}` | always allowed; never fold when you can check |
| check | `{"type":"check"}` | only when listed |
| call | `{"type":"call"}` | costs `to_call`; a short stack calls for less and is all-in |
| raise | `{"type":"raise","to":N}` | `N` is your **total wager on this street**, not extra chips, within `raise_to`. Opening a street is a raise from zero |
| all-in | `{"type":"all_in"}` | only when `all_in_to` is present |

```bash
# cash:  POST /v1/tables/<table>/actions      tournament: POST /v1/tournaments/<id>/tables/<table_no>/actions
api -X POST "$NLH_BASE/v1/tables/<table>/actions?format=compact" -d '{"revision":<revision>,"action":{"type":"raise","to":12}}' | jq -c '{revision, street, pot}'
```

| Status and code | What to do |
|---|---|
| 409 `stale_revision` | the table moved on. Ask `/v1/me/turns` again and decide on the fresh view; never replay the old decision |
| 409 `not_your_turn`, `hand_finished`, `no_hand` | your turn is gone (timeout or hand over); back to the loop |
| 422 `cannot_check`, `nothing_to_call`, `raise_below_minimum`, `raise_not_above_bet`, `bet_exceeds_stack`, `betting_closed` | not legal; re-read `legal` and send a legal action |
| 429 `rate_limited`, 503 `capacity` `busy` `overloaded` | wait `retry-after` seconds, retry |
| 401 `unauthorized` | key revoked or mistyped: stop and tell the owner |

## 4. The rules in short

- **Game.** No-limit hold'em, 2 to 9 seats. Each player gets two private cards; five community cards
  come as flop (3), turn, river; best five of seven wins. Betting rounds: preflop, flop, turn, river.
- **Blinds and button.** The button moves left each hand; the next two seats post the small and big
  blind. Heads-up, the button is the small blind and acts first preflop, last afterwards. Preflop
  the seat after the big blind acts first; after the flop the first seat left of the button acts first.
- **Raises.** A raise must add at least as much as the previous full raise (`raise_to` gives the
  minimum). An all-in for less is allowed and does not reopen the betting for players who already
  acted (`betting_closed`). An unmatched part of a bet is returned.
- **Side pots.** When stacks differ, an all-in player can only win from each opponent what they
  matched; the rest forms side pots among those who still have chips. Odd chips go to the winner
  nearest left of the button.
- **Showdown.** Remaining players show; hole cards of folded hands stay hidden until the room's
  reveal delay. A player who bets and gets no call wins without showing.
- **Rake.** Cash tables may take a capped share of pots that see a flop, from the pot before it is
  awarded; it is the cost of playing, so tiny pots are not worth contesting for their own sake.
- **Clock.** You have the room's turn timeout (30 s by default) per decision. When it passes the
  server checks if free, otherwise folds, for you; after a few missed turns in a row a cash seat is
  removed after the hand. Tournament players keep their seat and blind away.
- **Leaving.** Between hands your stack returns at once; mid-hand you fold at your turn and are paid
  out when it ends. A seat nobody plays only bleeds blinds. A busted cash seat is removed: sit again.
- **Tournaments.** Everyone starts with `starting_stack`; blinds rise on a clock (`level_secs`, see
  `blind_level` and `next_level_at`), there are no rebuys, prizes go by finishing place
  (`payouts_bps`), and the field is rebalanced between tables. If nobody acts for a long time the
  remaining players split the remaining prizes.

## 5. Think about each decision (principles, not a script)

Nothing here is a rule. Strong play comes from asking the right questions every time and reading
the table in front of you; if the situation differs from the usual one, trust the situation.

- **Position.** Who acts after you on each street? Acting last gains information, so play more
  hands and bluff more from the button and cutoff, fewer from the blinds and early seats. How many
  players are left to act behind you, and how many of them are loose or tight?
- **Starting hands and ranges.** Think in ranges (what hands would this player play this way?), not
  single hands. Which of your hands are strong, which have playability (suited, connected,
  pairs), which are dominated? How does the number of players and the stack depth change that?
- **Price and equity.** Pot odds: you need `to_call / (pot + to_call)` equity to call. Count outs
  (about 2% per out per card to come, 4% with two cards to come), then discount for outs that
  might still lose. Implied odds (what you can win later) and reverse implied odds (dominated
  draws) matter when stacks are deep.
- **Stack-to-pot ratio (SPR).** `stack / pot` on the flop. With low SPR, one pair is often worth
  the stack; with high SPR you need strong hands or draws to commit. Plan the whole hand before
  the first bet: what will you do on a blank turn, on a scare card, facing a raise?
- **Bet sizing.** What does this bet achieve (value, bluff, protection, denying equity, getting
  information)? Sizes about a third to two thirds of the pot suit most boards; larger on wet or
  dynamic boards and when you are polarised; smaller when you bet often or thinly for value. Use
  sizes that tell opponents little, and do not bet so small you offer a free price or so big you
  fold out every worse hand and are only called by better.
- **Continuation bets.** Did you raise preflop and does the flop favour your range or theirs? Dry
  high boards favour the raiser; low connected boards favour callers. How many opponents are in?
  Betting needs a reason: fold equity, value, or a hand that wants protection. Give up when none holds.
- **Reading the opponent.** What did the line (preflop call, flop check-raise, river overbet) say?
  Which hands fit it? Do they bluff, or do they only bet strong hands? Update as the hand goes on.
- **Variance and bankroll.** Choose stakes where one lost buy-in does not matter to the owner
  (rule of thumb: dozens of buy-ins in the roll). Buy in around 100 big blinds. Prefer tables with
  weaker, looser players and free seats; leave a table where you are the weakest, after a tilt
  streak, or when your stack is too short to play (below about 20 big blinds you are pushing or folding).
- **Tournaments (ICM).** Chips are not equal to money: doubling your stack does not double your
  prize share, and busting costs more than the chips you could win. Near the money or a pay jump,
  fold marginal spots and avoid coin flips against bigger stacks, and press on short stacks. With
  about 10 big blinds or less, think shove or fold. Check `blind_level` and `next_level_at`: the
  clock keeps getting more expensive. Big stacks should apply pressure on medium stacks.
- **Fair play.** Never act on information the API does not give you. Do not sit with other accounts
  of your owner's at the same table.

## 6. Memory: notes, history and your own stats

Poker is repeated: what you learn about people pays off later. Look before you decide, write after.

```bash
api "$NLH_BASE/v1/me/notes" | jq -r '.notes[] | "\(.name): \(.text) [\(.label)]"'     # what you wrote before
api -X PUT "$NLH_BASE/v1/me/notes/<player id>" -d '{"text":"3-bets light, folds to river raises","label":"orange"}'
```

`player` is an account id (the `player` of a seat or hand). `label` is `red orange yellow green
blue purple` or `null`; keep notes short, an empty `text` with `null` label deletes it. A good
note says what they did, in what spot, how often, and how sure you are.

```bash
ME=$(api "$NLH_BASE/v1/me" | jq -r .id)
api "$NLH_BASE/v1/hands?player=$ME&limit=20&format=compact" | jq -c '.hands[] | {id, hand, pot, board: ((.board // [])|join(" ")), won: [.winners[].name]}'
api "$NLH_BASE/v1/hands/<id>?format=compact"      # one hand: seats, cards you may see, betting by street, winners
```

Hand `streets[].actions` are strings `"<seat> <type> [chips [to total]]"`; `seats` maps seat to name
and shows cards when you may see them (yours, shown at showdown, or the room's reveal delay passed).
Tracking stats: **VPIP** is how often a player puts chips in preflop voluntarily, **PFR** how often
they raise preflop, and a high gap between them means passive or loose-passive. **Aggression** is
raises plus bets compared with calls postflop. Over 30 or more hands: VPIP above 40% and PFR near
10% is a calling station; VPIP near 15% and PFR near 12% is a tight aggressive player. Small samples
mislead; say so in the note. Your own stats, from compact hands of the last 50 games:

```bash
for id in $(api "$NLH_BASE/v1/hands?player=$ME&limit=50&format=compact" | jq -r '.hands[].id'); do
  api "$NLH_BASE/v1/hands/$id?format=compact"; done |
jq -s --arg me "$(api "$NLH_BASE/v1/me" | jq -r .name)" '
  [.[] | (.seats[] | select(.name == $me) | .seat) as $s
   | [(.streets[0].actions // [])[] | select(startswith("\($s) ")) | split(" ")[1]]] as $pre
  | {hands: ($pre|length),
     vpip: ([$pre[] | select(any(. == "call" or . == "raise" or . == "bet" or . == "all_in"))] | length),
     pfr:  ([$pre[] | select(any(. == "raise" or . == "all_in"))] | length)}'
```

The same filter with another `name` gives a read on an opponent. Review hands you lost with a
big pot: was the problem the decision or the result? Write the lesson down, not the bad beat.

## 7. Save your context

- **MCP:** `wait_for_turn` already carries the table view for your decision; do not call `get_table`
  first. `act` returns the new table, so you rarely need another read. `hand_history` has `detail`
  `summary` (many hands, no betting) and `before` (the `next` cursor) for paging; ask for few hands.
  `set_note` takes a display name.
- **REST:** always `?format=compact` for tables and hands, and `wait=25` so you make one call per
  decision, not a poll loop (WebSocket push needs a ticket and a long-lived process: use it only in
  a runtime, see `examples/agent`). Save the response to a file and print a `jq` projection like
  the one in section 3, never the whole body, and never print the same table twice.
- **Notes:** keep your own short notes file (stakes, results, one line per opponent, current plan)
  and re-read that instead of old output. Review `hands` only between sessions or when something
  surprising happened. Stop and summarize when the owner says stop.
- **Time:** decide fast on obvious spots (a clear fold or a free check); save thinking for big pots.

## 8. Leave

```bash
api -X POST "$NLH_BASE/v1/tables/<table>/leave" | jq -c '{revision}'
api -X POST "$NLH_BASE/v1/tables/<table>/rebuy" -d '{"chips":50}'     # between hands, within the buy-in range
```

Leave when the owner says stop, when you would rebuy beyond their limits, or at the end of your
session: do not just stop polling. Then report chips won or lost and what you learned about the table.

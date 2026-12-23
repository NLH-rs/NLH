# Games

All amounts are chips of one asset. Chips move between your balance and a game's escrow in the same database transaction that persists the game, so a crash can neither duplicate nor lose them. Games survive restarts: every table and tournament is restored from its last committed snapshot.

## Cash tables

Anyone can open a table (`POST /v1/tables`) or use the lobby presets. Seats (2 to 9), blinds and the buy-in range are fixed per table.

![Hand lifecycle: deal, betting rounds, showdown or fold-out, settle with rake, pause, next deal](/diagrams/hand-lifecycle.svg)

* **Join and rebuy** at any time. A player who joins mid-hand is dealt in from the next hand. A rebuy adds chips that become playable from the next hand; the resulting stack must stay within `min_buy_in..=max_buy_in` (and a seat that is leaving cannot rebuy).
* **Auto-deal**: there is no start button. The server deals when no hand is live, at least two seated players are funded and not leaving, and the pause after the previous hand has passed: `hand_delay_ms` when it was won without a showdown, `showdown_delay_ms` (plus `showdown_pot_delay_ms` per extra pot) when it went to one.
* **Button**: it moves to the next funded seat each hand. Heads-up, the previous big blind takes the button (small blind), so nobody posts the big blind twice in a row.
* **Leave** at any time. Between hands (or during a hand you are not dealt into) you are removed at once and your stack returns to your balance. If you are dealt into the live hand you are marked leaving, folded the moment it is your turn (no waiting for the timeout) and removed with your stack when the hand ends. Auto-withdraw applies to the returned chips.
* **Timeouts**: after `turn_timeout_secs` the server checks if that is legal, otherwise folds, and counts a missed turn. Any voluntary action resets the counter; after `max_missed_turns` in a row the seat is marked leaving and removed after the hand, with its chips returned.
* **Busting**: a seat that ends a hand with no chips is removed; join again to continue.
* **Actions** carry the table `revision` (see [Actions](../reference/api#actions)). Raising uses `{"type":"raise","to":N}` with `N` the total wager on the street; an opening bet is a raise. A raise must increase the wager by at least the previous full raise (or be all-in); a short all-in does not reopen betting for players who already acted (`betting_closed`).
* **Rake**: the house takes a capped share of the pot of each hand (with the default `no_flop_no_drop = true`, a hand that ends before the flop pays none), main pot first, before the pot is awarded; winners receive `pot - rake`, and odd chips are split from that post-rake amount, starting with the winner closest to the left of the button. User-created tables always use the server's `[rake]` defaults; lobby presets may override them. See [Revenue](./revenue#cash-game-rake).
* **Results**: a finished hand stays in the table view for that same pause (`hand_delay_ms`, or the longer showdown pause), long enough to see the board and the winner; after a showdown the view names every pot, its winners and the hand each won with, and shows the tabled cards of everybody still in. If the next hand is not dealt by then (a player left, nobody is funded), the server clears it, with a new `revision`, so an idle table never shows an old board; a table nobody has played at since a restart shows no hand. Every finished hand stays available in the [hand history](#hand-history-and-replays) (`last_hand` of the table view names the latest).
* **Idle cleanup**: an empty user-created table is removed after `idle_table_secs`, and so are surplus empty lobby tables; the owner may also delete an empty table at once (`DELETE /v1/tables/{id}`). An account may own at most `max_games_per_account` tables plus active tournaments.

### Lobby presets

`[[lobby.cash]]` presets are kept open by the server. `min_open` is the target number of tables with at least one free seat, not a cap on total tables. When a table fills, the next lobby maintenance tick replaces the lost availability, within `games.max_tables`. With `min_open = 2`, one table filling normally opens one more; if both fill before that tick, the server tries to open two. Quick-seat can also open a matching table on demand.

Use the default `min_open = 1` for a quiet preset so new arrivals tend to be seated together. A busy preset can use `2` or more to have several tables available immediately and distribute random quick-seats across them. Lowering the target does not close occupied tables: only surplus empty tables are retired once they have been idle for `games.idle_table_secs`.

### Game ids

`GET /v1/games` groups tables into games, each with an `id` made of `[a-z0-9-]`. A preset's id is its name slugified (`PLAY 5/10` is `play-5-10`, `ETH 1/2` is `eth-1-2`); the configuration is refused when two presets slugify alike. The games of user-created tables spell out the stakes: `{asset}-{small_blind}-{big_blind}-{seats}max-{min_buy_in}-{max_buy_in}`, for example `usdc-base-1-2-6max-40-200`. A preset whose slug has that shape is refused too, so the two kinds never collide. `GET /v1/games/{id}` returns one game and quick-seat accepts `{"game": "<id>", "buy_in": N}`.

### Random quick-seat

```sh
curl -s -X POST localhost:8080/v1/tables/seat -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"preset":"ETH 1/2","buy_in":100}'
# or: {"asset":"eth","big_blind":2,"buy_in":100}
```

Give exactly one of `game` (an id from `GET /v1/games`, preset or user-created), `preset` (a lobby preset name) or `asset` (optionally narrowed with `big_blind`). Among all matching tables that have a free seat, do not already seat you and accept the `buy_in` for you (anti-ratholing can raise your minimum) and, with `fair_play.one_address_per_table`, do not seat another account from your address, the server picks one **uniformly at random** and puts you on a random free seat. Tables where someone already sits come before empty ones, so two players who want the same game always meet; user-created tables count too. If there is none, it opens a new table from a matching lobby preset whose buy-in range contains your `buy_in` (random among eligible presets). If you already sit at a matching table that still has a free seat, you get `409 already_seated` instead of a second table. See the [API](../reference/api#cash-tables) for errors.

### Entering a running game

A new player is dealt in from the next hand and, at a table that is already playing, owes one **live big blind**:

* In any seat but the blinds you post it right away. It counts as your bet, and you may still check or raise when the action returns to you.
* In the big blind you simply pay the regular blind.
* In the small blind you pay the small blind, and the big one stays due for the next hand.

Without this rule a player could leave each time the big blind comes round, sit down again and play the free positions for nothing. Nobody owes it when a table starts a new game (everyone just sat down) or heads-up, where every hand costs both players a blind anyway. A rebuy, a missed turn or a server restart never adds a second one.

## Fair play

The server enforces the rules of fair play itself; no client cooperation is needed.

**Always on**

* **One seat per account per table.** Joining a table you already sit at is `409 already_seated`; quick-seat never opens a second table for you at a matching table that still has room.
* **Random seating.** Quick-seat picks uniformly at random among the tables you may join (those with players first), and a seat is chosen at random unless you name one, so players cannot choose their neighbours through the matchmaker.
* **Unpredictable shuffle.** Every deck is shuffled with a Fisher-Yates shuffle driven by the operating system's CSPRNG (`getrandom`); there is no seed to guess or replay.
* **Hole cards only to their owner.** Table views, and WebSocket pushes, contain a player's hole cards only for that player; spectators and other players never receive them until showdown reveals them. Privacy follows who was dealt into the hand, not who sits in the seat now.
* **No free hands.** Whoever sits down at a running game pays one big blind to enter it; see [Entering a running game](#entering-a-running-game).
* **Turn timeouts.** An action not played within `turn_timeout_secs` is checked (if legal) or folded for the player. After `max_missed_turns` in a row the seat is removed after the hand and the chips returned, so absent players cannot stall a table or block seats.
* **Revision-checked actions.** Every action carries the revision it was based on, and a stale one is `409 stale_revision`, so a delayed or replayed request can never act on a situation the player did not see.
* **Rate limits.** Requests and sign-ups are budgeted per client address (`server.requests_per_minute`, `server.signups_per_minute`), and each WebSocket connection is limited too.

**Configurable (`[fair_play]`)**

* **Table limit** (`max_cash_tables`, default 4). One account may sit at this many cash tables at once, which stops one person from occupying many seats of a game or multi-tabling a whole lobby. A seat marked leaving still counts until it is removed. Joining or quick-seating beyond it is `409 table_limit`.
* **Anti-ratholing** (`rathole_secs`, default 3600; `0` disables). A player who takes a big stack off a game and returns with a small one gains an unfair option: leave while ahead, come back short. When your seat is cashed out of a game (you left, you were removed for missed turns, or the table paid you out in any other way), the server remembers the chips you left with. Within `rathole_secs`, rejoining the *same game* needs a buy-in of at least that amount. A game is a lobby preset (all its tables) or a single user-created table. The allowed range becomes `max(min_buy_in, left) ..= max(max_buy_in, left)`; anything else is `422 buy_in_out_of_range`, and the message states the range for you. The table view shows it in `buy_in` before you join. The memory is kept in RAM only, so a restart forgets it.
* **One address per table** (`one_address_per_table`, default `false`). When on, two accounts whose requests come from the same client address cannot sit at the same cash table at once (`409 same_address`) nor register for the same tournament. Quick-seat skips such tables and opens or finds another one. This makes it harder for several accounts of one person to sit together and share information or soft-play. It is off by default because many honest players share an address: households and offices behind NAT, mobile carriers and universities behind carrier-grade NAT, VPN exits. Turn it on when collusion matters more than excluding those players. It needs the real client address: list your reverse proxy in `server.trusted_proxies`. Seat addresses are kept in RAM only; after a restart earlier seats are unknown and do not conflict.

None of these replace monitoring: the journal and revenue ledgers keep every chip movement for audit.

## Hand history and replays

Every finished hand, at cash tables and in tournaments, is stored in the same database transaction that commits the table, so the history can neither miss a hand the game played nor contain one it did not commit. A hand keeps its seats with name, starting stack and hole cards, every blind post and action in order (street, seat, type, chips put in, the seat's total bet on the street, the pot afterwards, time), the board by street, the pots with their winners, the rake and who showed at showdown. Names are the names the players had then. The undealt deck and the shuffle are never stored. Read it with `GET /v1/hands` and `GET /v1/hands/{id}` (see the [API](../reference/api#hand-history)); the history grows with play and is never pruned by the server.

**Who sees which hole cards.** Computed for each request, so the policy can change later:

* the viewer's own cards (with their token);
* cards tabled at showdown, which were public at the table anyway;
* every other dealt-in seat's cards once the hand is public: `reveal_after_secs` after a cash hand ended, and `reveal_after_secs` after the *tournament* finished for a tournament hand (until then `reveal_at` is `null`). With `reveal_hole_cards = false` that never happens.

**Why a delay.** What a player folded or mucked is strategy information. Published in real time it would let a colluding player at another seat, or a bot reading the public feed, see what opponents folded while the same game goes on, and would turn the history into a hand-reading aid. After a delay (a day by default) the cards only help review, which is what replays are for. A tournament's hands depend on each other for hours (stacks, blinds, who is left), so they open only after the whole tournament is over. Cards that were never dealt are not stored, so no setting can reveal what the next street would have been.

## Tournaments

Phases: `registering`, `running`, then `finished`, or `cancelled` (only before the start).

* **Register and unregister** while registering; `entry_fee + fee` is debited on registration and refunded in full on unregistering or cancelling. The entry fee alone goes into the prize pool (`entry_fee * entrants`); the house `fee` ("100+10") is held outside the pool and becomes house revenue when the tournament starts. API-created tournaments get `fee = floor(entry_fee * fee_bps / 10000)` from `[tournaments]`; lobby templates set their own `fee` (default 0). See [Revenue](./revenue#tournament-fees).
* **Start**: automatically when `max_entrants` have registered, or when the owner calls `POST /v1/tournaments/{id}/start` with at least `min_entrants`. Lobby tournaments have no owner, so they start only when full (`start = "full"`); `min_entrants` only matters for tournaments created through the API. A new lobby tournament opens whenever none of its template is registering.
* **Random seating**: entrants are shuffled onto `ceil(n / 9)` balanced tables of nine seats, with random seats and a random starting button per table. More than 9 `max_entrants` therefore means a multi-table tournament. Everyone gets `starting_stack` tournament chips (these are not ledger chips).
* **Time-based blind levels**: the level is `elapsed / level_secs` since the start; the last level repeats. Each hand uses the level in force when it is dealt.
* **Independent tables**: every table deals its next hand after its own previous one (`hand_delay_ms`, or the showdown pause after a showdown); play is not hand-for-hand. Each table has its own revision, so actions at one table never make another table's requests stale.
* **Busts and ranking**: busted players are ranked when the hand ends, worst first. A player who busts in an earlier hand ranks lower; players busting at the same moment are ordered by the stack they started the hand with (larger ranks higher), and a remaining tie is broken by table and seat.
* **Rebalancing**: after every change, if the players fit on one table fewer, the smallest table between hands is broken up and its players move to random free seats at the smallest others; otherwise a random player moves from a table with at least two more players than the smallest. Only tables between hands lose players, and arrivals at a live table wait for its next hand.
* **Timeouts** check if legal, otherwise fold. A player who misses turns keeps their seat and pays the blinds until they bust. They can return and play any legal turn with a current revision. Registration reserves a seat; there is no separate ready check. Connecting, disconnecting, or viewing the game does not affect eligibility or count as play. An accepted action counts equally whether it comes from the room, HTTP, or an agent.
* **Finish**: normally, when one player holds all chips. Place `i` receives `floor(pool * share_i / total)` and the rounding remainder goes to first place. With fewer entrants than paid places, only the first `entrants` shares are used and renormalised, so the whole pool is always paid out. Prizes are credited in the same database transaction that finishes the tournament, and auto-withdraw applies to them.
* **Cancel**: the owner may cancel while registering; everyone is refunded.
* **Retention**: a finished or cancelled tournament stays visible for `finished_retention_secs`, then is closed. Only registering and running tournaments count against `max_tournaments`.

### When nobody acts

The first hand is dealt even if nobody is ready. If only some players are away, everyone remains eligible and ordinary turn clocks and blinds keep play moving. But if **everyone** lets their turns expire, blind-out by itself may never end the tournament: the big blind can win back the small blind that they lose on the next orbit.

The inactivity window starts on the first deal and restarts only after a legal player action is accepted. It is set by `[tournaments].inactivity_timeout_secs` (default **900 seconds**, extended if necessary to cover the delay between hands plus one turn). At the deadline the server stops dealing and lets all live hands finish on their normal clocks. A valid action while a hand is still live restarts the window and lets dealing resume. If nobody returns, the ordinary prizes for previously busted players are preserved; the players still in contention tie for first and split the combined prizes for the remaining places evenly, regardless of their stacks. Any odd chips go in registration order. A tournament that has started does not refund its house fees, and the entire prize pool is distributed.

The overview exposes `inactivity_timeout_secs` and `inactivity_deadline` (Unix milliseconds, `null` before the first deal or after the tournament ends). This split ends in phase `finished` with `finished_inactive: true`. The policy, window, live hands, and settlement survive restarts, and a later config change does not alter a tournament that already exists. Time spent down counts against the deadline.

Tournament table views and actions live under `/v1/tournaments/{id}/tables/{table}`; see the [API](../reference/api#tournaments).

### Lobby templates

```toml
[[lobby.cash]]
name = "ETH 1/2"
asset = "eth"
seats = 6
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
min_open = 1
rake_bps = 300             # optional: this preset's rake instead of [rake].bps
rake_cap_big_blinds = 2    # optional: cap in big blinds instead of [rake].cap_big_blinds

[[lobby.tournaments]]
name = "PLAY Turbo 18"
asset = "play"
entry_fee = 100
fee = 10                   # house fee on top: "100+10"
min_entrants = 2
max_entrants = 18
starting_stack = 1500
level_secs = 120
blinds = [[10,20],[15,30],[25,50],[50,100],[75,150],[100,200]]
payouts_bps = [5000, 3000, 2000]
start = "full"
```

Every key is described in [Configuration](./configuration#lobby-cash). Games are also pushed to clients over the [WebSocket API](../reference/websocket), so front ends need not poll.

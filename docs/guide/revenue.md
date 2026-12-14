# Revenue

nlh earns for the house in three ways. Every chip the house takes is recorded in an append-only `revenue` ledger table, per asset and kind, and stays inside the accounting invariant, so the operator can always tell where each chip went.

| Kind | Source | Booked |
|---|---|---|
| `rake` | A share of each cash-game pot. | When the hand settles. |
| `tournament_fee` | A fee charged on top of each tournament entry. | When the tournament starts. |
| `withdrawal_fee` | The `withdrawal_fee` of an on-chain asset. | When the withdrawal is confirmed. |

Everything is in chips of the asset concerned. Tournament prize pools never carry a house cut: the entry fee goes entirely into the pool and the fee is paid on top.

## Player invitations

`[referrals]` sets `inviter_bps = 500` (5%) and `friend_bps = 1000`
(10%). Set both to zero to stop rewards. Their sum cannot exceed 10000.
The room pays from **real-money game revenue only**, never from deposits,
withdrawals, virtual chips or prizes. The account created with an invitation
keeps that inviter permanently. Rates in effect at settlement apply.

Each player's share of rake is weighted by chips committed, including
folded bets and excluding uncalled returns. Each tournament entrant accounts
for their own house fee at start. Each reward rounds down to whole chips
per settlement. For a fee of 100 chips, the friend receives 10, their inviter
receives 5 and the house books 85. For small fees a reward can be zero.
Credits and **net** revenue commit in the same transaction as the game.

## Cash-game rake

```toml
[rake]
bps = 500               # 500 = 5%; 0 disables the rake; at most 10000
cap_big_blinds = 3      # most chips taken per hand, in big blinds; 0 = no cap
no_flop_no_drop = true  # hands that end before the flop are not raked
```

The defaults are 5%, capped at 3 big blinds, no rake before the flop. The rake of a hand is:

```text
rake = min( floor(pot * bps / 10000), cap_big_blinds * big_blind )     (no cap when cap_big_blinds = 0)
```

* **Floor**: fractions of a chip stay with the winners.
* **Pot**: the total of all pots of the hand. Uncalled bets are returned to their owner before the rake is computed, so they are never raked.
* **Main pot first**: the rake is deducted from the pots in order, starting with the main pot and moving on to a side pot only when the main pot is used up. This happens before any pot is awarded, so winners receive `pot - rake` and the odd-chip split works on the post-rake amounts (see the odd chip rule in [Games](./games#cash-tables)).
* **No flop, no drop**: with `no_flop_no_drop = true` a hand that ends before the flop is dealt (everyone folds to the big blind, for example) is not raked at all. A hand where players go all-in before the flop and the board is then run out **is** raked, because the flop is dealt.
* The rake is taken in the same database transaction that persists the hand's result, so a crash cannot lose or duplicate it.

### Per-preset overrides

A lobby preset may replace the two numbers; `no_flop_no_drop` always comes from `[rake]`:

```toml
[[lobby.cash]]
name = "ETH 1/2"
asset = "eth"
seats = 6
small_blind = 1
big_blind = 2
min_buy_in = 40
max_buy_in = 200
rake_bps = 300            # 3% instead of [rake].bps
rake_cap_big_blinds = 2   # 2 big blinds instead of [rake].cap_big_blinds; 0 = no cap
```

**User-created tables** (`POST /v1/tables`) always use the server defaults from `[rake]`. Clients cannot set or change the rake: a body with a `rake` or `rake_bps` field is rejected like any unknown field (`422 invalid_body`). The effective policy is visible to everybody as `config.rake` in the table view and as `rake` in the table lobby, for example `{"bps":500,"cap":30,"no_flop_no_drop":true}` (`cap` is already in chips, `0` meaning no cap). A finished hand reports the chips taken as `hand.rake` and per pot as `hand.pots[].rake`; `pots[].amount` is what was awarded after the rake.

Tournaments take no rake.

## Tournament fees

An entry is written "100+10": 100 chips go into the prize pool and 10 chips are the house fee, charged on top. A player therefore pays `entry_fee + fee`.

* **API-created tournaments** get the fee from the server: `fee = floor(entry_fee * fee_bps / 10000)` with `fee_bps` from `[tournaments]` (default 1000, which is 10%). The fee is part of the tournament configuration (`tournament.config.fee`, and `fee` in the tournament lobby). Clients cannot set it; a `fee` field in the request is `422 invalid_body`.
* **Lobby templates** state their own `fee` (default 0).

```toml
[tournaments]
fee_bps = 1000     # 1000 = 10%; at most 10000
```

Lifecycle of the fee:

1. **Registering** debits `entry_fee + fee` from the balance into the tournament's escrow.
2. **Unregistering** or **cancelling** refunds both in full, so nothing is earned from a tournament that never starts.
3. **Start** books `fee * entrants` from the escrow into the revenue ledger as `tournament_fee`. The prize pool (`entry_fee * entrants`) stays in escrow until the prizes are paid.

## Withdrawal fees

The `withdrawal_fee` of an on-chain asset is charged on top of the withdrawn chips and held with them while the withdrawal is open. It is booked as `withdrawal_fee` revenue at the moment the withdrawal is **confirmed**. A `failed` or `cancelled` withdrawal refunds `chips + fee`, so unconfirmed withdrawals never produce revenue. See [Payments](./payments#withdrawals).

## The ledger and the invariant

The `revenue` table has one row per booking (asset, kind, chips, reference game or withdrawal, time). Database triggers forbid `UPDATE` and `DELETE`, require the escrow of the same asset for game revenue, and book each tournament and each withdrawal fee at most once. For every asset the whole system satisfies:

```text
deposits + play grants  ==  balances + game escrow + withdrawal holds + confirmed withdrawn chips + house revenue
```

A confirmed withdrawal leaves the books as `chips` (sent on chain) plus its `fee` (revenue). The sum of balances must also match the journal. `GET /v1/admin/treasury` reports `invariant_ok` per asset and overall; the integration tests and the [end-to-end simulation](./testing#end-to-end-simulation-docker-anvil-payroof) assert it, including after rake and fees.

## Reading revenue

Admin endpoints need `NLH_ADMIN_TOKEN` (see the [API reference](../reference/api#admin)).

```sh
curl -s $BASE/v1/admin/revenue -H "authorization: Bearer $NLH_ADMIN_TOKEN"
```

```json
{ "since": null,
  "assets": [ { "asset": "eth", "rake": "6", "tournament_fee": "0", "withdrawal_fee": "1", "total": "7" },
              { "asset": "play", "rake": "30", "tournament_fee": "10", "withdrawal_fee": "0", "total": "40" } ] }
```

* `?asset=<id>` restricts the report to one asset (unknown ids are `422 invalid_request`).
* `?since=<unix ms>` counts only bookings made at or after that time, so the figures of a period are one request away.
* Amounts are chips, written as decimal strings because they are sums that can exceed what a JSON number holds exactly.
* `GET /v1/admin/treasury` carries the lifetime totals as `revenue` in each asset's entry.

Revenue stays on the ledger as house-owned chips. For an on-chain asset, the matching base units sit in your wallets: deposits go to watch-only addresses and the hot wallet only pays withdrawals, so sweeping and treasury management of the house share is up to you.

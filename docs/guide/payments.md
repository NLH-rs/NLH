# Payments

nlh supports native coins and ERC-20 tokens on any number of EVM chains (`[[chains]]`, for example Base and Arbitrum side by side). Deposits arrive at watch-only addresses managed by [Payroof](https://payroof.github.io/payroof/); withdrawals are signed and broadcast by nlh's own hot wallet. `play` assets involve no chain and can be neither deposited nor withdrawn.

Payments are enabled when at least one `native` or `erc20` asset is configured. That requires at least one `[[chains]]` entry, `[payroof]`, `NLH_PAYROOF_TOKEN` and `NLH_PAYROOF_WEBHOOK_SECRET`; `nlh check-config` tells you what is missing.

![Money path: deposit, credited chips, play, withdrawal request, on-chain payment, with the withdrawal status states below](/diagrams/money-flow.svg)

## Units, chips and dust

Each on-chain asset has a `unit`: base units per chip. Chips are integers (`u64`, never above `i64::MAX`); all game, balance and limit amounts are in chips.

* A deposit of `amount` base units credits `amount / unit` chips (integer division).
* The remainder is stored as `dust` (base units) on the deposit receipt. A deposit below one chip records a receipt with `chips: 0` and credits nothing. Dust is never credited later; it stays on the receipt and is summed per asset in the admin treasury report.
* A withdrawal of `chips` sends exactly `chips * unit` base units (`amount` in the API).

With `unit = "1000000000000"` for ETH (1 chip = 0.000001 ETH), a deposit of 1.5 ETH credits 1,500,000 chips; a deposit of `1500000000000123` wei credits 1500 chips and records 123 wei of dust. A deposit that cannot be credited, because the amount exceeds the supported chip range or would push a balance above `i64::MAX` chips, is **rejected**: nothing is credited, but the transfer is recorded as a `rejected` receipt with a `reason`, and the webhook answers `204` (a retry could never succeed). The account sees the receipt in `GET /v1/deposits` (`status`, `reason`, `chips: 0`); the operator sees all of them with `GET /v1/admin/deposits` and in the treasury report (`rejected_deposits`, `rejected_base_units`). The funds stay with the house, so resolving them is a manual decision.

## Setup

1. Create a Payroof project of the kind `create2` (**Deposit contracts** in Payroof Wallet) and an API credential with the `references` permission. Every player then pays into a deposit contract of their own, and you collect the money of many players into your address in one transaction, without sending gas to each address first. The Payroof server needs a `create2_factory` on every chain you use. A `bip32` project (**Regular addresses**) works too: nlh treats both alike. Put the credential in `NLH_PAYROOF_TOKEN`. Set `[payroof] project` to the project name.
2. Configure `[[chains]]`, `[payroof]` and the assets in `nlh.toml` (see [Configuration](./configuration)). Every chain id must be watched by the Payroof deployment, and every asset names its `chain`.
3. Register a webhook in Payroof that points at nlh and subscribes to `confirmed` (`seen` may be subscribed too; nlh acknowledges it and ignores it):

   ```sh
   curl -s -X POST https://payroof.example.com/v1/projects/my-poker/webhooks \
     -H "authorization: Bearer $PAYROOF_TOKEN" -H 'content-type: application/json' \
     -d '{"url":"https://poker.example.com/v1/payroof/webhook","events":["seen","confirmed"]}'
   # {"id":"wh_…","secret":"whsec_…", …}
   ```

   The secret is shown once; put it in `NLH_PAYROOF_WEBHOOK_SECRET`. Creating a webhook needs the `webhooks` permission, which may belong to a different credential than the one nlh uses. The URL must be reachable from Payroof, so terminate TLS in front of nlh ([Deployment](./deployment)).
4. Create the hot wallet, fund it with a float of the native coin (gas) and of every token you pay out, and put its key in `NLH_PAYOUT_PRIVATE_KEY`.
5. Start nlh. `GET /readyz` checks the database and the RPC; `GET /v1/admin/treasury` (with `NLH_ADMIN_TOKEN`) shows the hot wallet address and balances.

## Deposit flow

```sh
curl -s localhost:8080/v1/deposit-address -H "authorization: Bearer $TOKEN"
# {"address":"0x…","reference":"acct-…","watch_until":1767830400000,"assets":["eth-base","usdc-base","eth-arb","usdc-arb"],
#  "chains":[{"chain":"eip155:8453","chain_id":8453,"name":"Base","address":"0x…","assets":["eth-base","usdc-base"]},…]}
```

* On the first call nlh asks Payroof to allocate the reference `acct-<account uuid>` (`PUT /v1/projects/{project}/references/{reference}`). The call is idempotent and concurrent first calls converge on one address.
* Payroof watches an address that was never paid for a limited time (7 days by default). nlh repeats the call when a player asks for the address and Payroof's last answer is older than an hour, which starts that time anew. `watch_until` tells when it ends. If the address has expired, the player gets a new one; nlh keeps the former one on record. The first confirmed deposit of at least the asset's `retain_minimum` in Payroof makes the address permanent (`watch_until` is `null`). A payment to an expired address is not credited; Payroof Wallet still finds the money with its full check.
* The address is normally the same on every chain. Deposit contracts can differ when chains have different factories or fee terms, so each chain lists its own `address`. A chain Payroof cannot offer yet is left out. A deposit is credited to the asset of the chain it arrived on, so `USDC` on Base and on Arbitrum are separate balances.
* When a transfer is confirmed, Payroof POSTs a signed webhook to `/v1/payroof/webhook`. nlh verifies `payroof-signature: v1=<hex>` (an HMAC-SHA256 over `timestamp + "." + raw body`, keyed by the decoded `whsec_` secret, compared in constant time), rejects timestamps further than `webhook_tolerance_secs` from now, and requires `payroof-id` to equal the event id.
* Only `confirmed` events credit chips, exactly once per Payroof `transfer`, so redeliveries are safe. Other events (`seen`, ...) are acknowledged with `204` and ignored.
* Events for another project, another chain, an unconfigured asset, an unknown reference or an address that does not belong to the referenced account are logged and acknowledged with `204`, so Payroof does not retry them forever. Database trouble answers `503`, so they are retried.

`GET /v1/deposits` lists the account's receipts (`transfer`, `asset`, `amount`, `chips`, `dust`, `tx`, `block`, `status`, `reason`, ...).

## Withdrawals

```sh
curl -s -X PUT localhost:8080/v1/me/payout -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -d '{"address":"0x70997970c51812dc3a010c7d01b50e0d17dc79c8","auto_withdraw":false}'

curl -s -X POST localhost:8080/v1/withdrawals -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' -d '{"asset":"eth","chips":5000}'
```

* `address` defaults to the saved payout address. It must be `0x` plus 40 hex digits, all lowercase or a valid EIP-55 checksum; the zero address is refused.
* `chips` must lie within the asset's `min_withdrawal..=max_withdrawal`.
* Deposits must be played through before they can leave, see [Withdrawal safeguards](#withdrawal-safeguards): a request above what the account may withdraw now is `422 withdrawal_locked`.
* **Fee semantics.** The `withdrawal_fee` (chips) is charged **on top**: the account is debited `chips + fee` into a hold, the recipient receives `chips * unit` base units, and the fee stays with the house to cover gas (the hot wallet pays the real gas in the native coin). It is booked as `withdrawal_fee` [revenue](./revenue#withdrawal-fees) when the withdrawal is confirmed; a failed or cancelled withdrawal refunds `chips + fee`. Insufficient balance for `chips + fee` is `422 insufficient_funds`.
* The withdrawal starts as `pending` and carries `available_at` (Unix ms), the earliest time the payout worker takes it. Cancelling (`DELETE /v1/withdrawals/{id}`) is possible only while it is `pending` and refunds `chips + fee`; later states answer `409 conflict`.

| Status | Meaning |
|---|---|
| `pending` | Funds held, waiting for the payout worker. |
| `signed` | The signed transaction is persisted (nonce and `tx_hash` set); it may not be broadcast yet. |
| `broadcast` | Sent to the node, waiting for the chain's `confirmations` blocks. |
| `confirmed` | Final: paid out. `block` holds the block number. |
| `failed` | Final: not paid, `error` explains, `chips + fee` refunded. |
| `cancelled` | Final: cancelled by the user while pending, refunded. |

Without `NLH_PAYOUT_PRIVATE_KEY` (or with `payout.enabled = false`) the workers are off: withdrawals are accepted and stay `pending` until you enable it, or users cancel them.

## Withdrawal safeguards

Two safeguards, configured in [`[withdrawals]`](./configuration#withdrawals), make deposit-and-withdraw laundering and the theft of a stolen account token harder. Both apply to every on-chain asset and to automatic withdrawals alike.

### Play-through

Per account and withdrawable asset nlh keeps `deposited` (chips credited by deposits) and `turnover` (chips the account put into real-money pots). Turnover counts at settlement, as the chips each player contributed to the pot of a finished cash hand after uncalled bets were returned (the weighting [referral](./revenue) shares use), and the whole entry (buy-in plus fee) of a tournament when it starts. Play chips never count.

With `required = ceil(deposited * playthrough_bps / 10000)`, the part of the deposits that is still locked is

```
locked = deposited - floor(deposited * min(turnover, required) / required)
```

(zero once `turnover >= required`). Both roundings go against the player, so a chip never unlocks early. What an account may withdraw now is `max(0, balance - locked)`: winnings above the deposits are free at once, deposited money unlocks in proportion to the play. Chips in a game are not in the balance; they come back with the result when the player leaves. Turnover beyond what the deposits so far require is not banked for later deposits.

`GET /v1/me` shows `withdrawable` and `locked` for every on-chain asset (`locked` is shown at most as large as the balance). A request whose `chips + fee` exceeds `withdrawable`, whether through `POST /v1/withdrawals` or the web client, is refused with `422 withdrawal_locked`, and the message states the most chips that can be sent now and how many more chips of play release the rest. Automatic withdrawals only queue what is withdrawable; the rest of a cash-out stays in the balance.

Example with `playthrough_bps = 10000`: an account deposits 5000 chips and cannot withdraw any. It plays 200 chips into pots (4800 stay locked) and wins 300 on top. Its balance is 5300 and its withdrawable amount 500. After it played 5000 chips in total, every chip is free.

### Delay and new addresses

A new withdrawal gets `available_at = created_at + delay_secs`. The payout worker takes `pending` withdrawals only from then on (still FIFO), so the owner can cancel it in the meantime, for instance after noticing a stolen token.

An address is new to an account the first time it withdraws to it or saves it as the payout address (`PUT /v1/me/payout`). A withdrawal to an address gets `available_at = max(created_at + delay_secs, first_seen + new_address_delay_secs)`. Cancelling or saving the same address again does not restart the clock, and so setting a thief's address and withdrawing a minute later still waits the full time. Another account's history does not count.

The safeguards do not stop colluding accounts: chips moved between accounts by deliberately losing hands count as turnover for both and turn into withdrawable winnings. They raise the cost of laundering; they do not replace fair-play monitoring, see [Fair play](./games#fair-play).

## Payout worker

Every `[[chains]]` entry has its own in-process worker; each owns the withdrawals of its chain (a withdrawal's `chain_id` is fixed when it is requested, from the asset) and its own nonce sequence of the shared hot wallet. A worker polls every `payout.poll_interval_ms`. Each pass:

1. **Once**, it verifies the RPC node serves the chain's `id`. A mismatch fails every pass until fixed.
2. **In-flight** withdrawals (`signed` and `broadcast`, in nonce order) are checked against their receipts: a receipt that reverted marks the withdrawal `failed` and refunds `chips + fee`; a successful one becomes `confirmed` once the chain's `confirmations` blocks (counting the one with the transaction) have passed; a transaction without a receipt is **re-broadcast** from the persisted raw bytes, which is idempotent and also covers restarts.
3. **Pending** withdrawals are taken FIFO while fewer than `payout.max_pending` are in flight and the network fee is acceptable (`base fee + priority fee <= ` the chain's fee cap; otherwise they wait). The gas limit is the configured minimum (`native_gas_limit`, `erc20_gas_limit`) or the node's `eth_estimateGas` plus 25% when that is higher, which L2s such as Arbitrum need. The worker reserves the amount and worst-case native gas for every outstanding signature, including after a restart. Token amounts are reserved per contract. New withdrawals wait if the wallet cannot fund the combined cost. This conservative check may delay signing while mined transfers are still awaiting confirmation.
4. For each one the nonce is reserved as the larger of the database counter and the node's pending nonce, an EIP-1559 transaction is built (native: `to` is the address and `value` the amount; ERC-20: `to` is the contract and `data` is `transfer(address,uint256)`) with `max fee = min(2 * base fee + priority fee, fee cap)`, signed, and persisted as `signed` in **one** database transaction before anything is broadcast. Then it is broadcast and marked `broadcast`.

A payout is judged by its receipt: `status 1` confirms it, `status 0` fails and refunds it. Return data is never decoded, so tokens whose `transfer` returns nothing, such as USDT on Ethereum mainnet, work like any other. Fees are per chain (`max_fee_per_gas_gwei`, `priority_fee_gwei` in `[[chains]]`): Ethereum a cap of tens of gwei, Polygon a tip of 25 to 30 gwei or more, BNB Smart Chain and the L2s a fraction of a gwei to a few gwei.

Infrastructure trouble (RPC down, node unreachable) only delays work; it never fails a withdrawal. A withdrawal fails only when it reverted on chain or can never be paid (asset removed from the config, invalid address). If another transaction consumed a nonce of the hot wallet, the worker logs it loudly and leaves the withdrawal for an operator. Because the signed transaction is stored before broadcast, a crash cannot double-pay or lose a payout. Do not use the hot wallet key anywhere else: foreign transactions disturb nonces.

## Auto-withdraw

Set `auto_withdraw: true` together with a payout address (`PUT /v1/me/payout`). Whenever chips **return from a game** to the balance of a withdrawable asset, nlh queues a withdrawal in the same database transaction. Returns that count: leaving a cash table (also by timeout or when forced out), and tournament prizes. Refunds of tournament entry fees (unregister, cancel), deposits and manual balance never trigger it.

The exact rule, with `returned` the chips that came back:

* `spendable = returned - withdrawal_fee`; nothing is queued if `returned < withdrawal_fee`.
* `send = min(spendable, max_withdrawal)`.
* A withdrawal of `send` chips is queued only when `send >= min_withdrawal`; the fee is charged on top, so the account is debited `send + fee <= returned`.
* Otherwise nothing happens and the chips stay in the balance. If `returned` exceeds `max_withdrawal + fee`, the excess stays in the balance as well.

* Chips still locked by the [play-through](#play-through) are not queued: `returned` is capped at what the account may withdraw now.

The queued withdrawal goes to the saved payout address and then follows the normal lifecycle (including the delays, and it can be cancelled while `pending`).

## Accounting invariant

For every asset: `deposits + play grants == balances + game escrow + withdrawal holds + confirmed withdrawn chips + house revenue`, where a confirmed withdrawal leaves as `chips` sent on chain plus its `fee` booked as revenue, and the sum of balances matches the append-only journal. `GET /v1/admin/treasury` reports `invariant_ok`, per-asset totals (sums are decimal strings, including `revenue` by kind, `dust` and the rejected deposits), withdrawal counts per status and the hot wallet's on-chain balances; `GET /v1/admin/revenue` and `GET /v1/admin/deposits` give the details. See [Revenue](./revenue#the-ledger-and-the-invariant).

## Hot-wallet security

::: warning Dedicated key only
Any transaction sent from the hot wallet outside nlh takes a nonce and can stall the payout queue. Use the key for nlh alone, and keep only a float in it.
:::

* The payout key lives only in a secret (`NLH_PAYOUT_PRIVATE_KEY_FILE`), never in the TOML or the image.
* Keep only a float in the hot wallet: enough for a few hours of withdrawals plus gas. Watch `GET /v1/admin/treasury` for its balance and the pending count.
* nlh holds no deposit keys: deposit addresses are watch-only for nlh. Sweep deposited funds to cold storage with your own wallet tooling and top up the hot wallet from there.
* Use a dedicated key and a trusted RPC endpoint. Set a conservative `max_fee_per_gas_gwei` and `max_withdrawal`.
* Back up the database: it holds the ledger, signed transactions and the nonce counters.

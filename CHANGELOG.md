# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [0.5.0] - 2026-12-08

### Added

- `[room]` configures how the web client presents the room: `name`,
  `tagline`, `description`, `logo` (a path on the web client's origin or a
  `data:image/` URI), `website`, up to six `links`, `stylesheet` (a path on
  the web client's origin), and `[room.theme]` with the default theme and
  felt, font stacks and per-theme colours (`[room.theme.dark]`,
  `[room.theme.light]`) from a fixed list of keys, including the room's own
  felt. Values are checked at start-up so they work under the web client's
  Content Security Policy. Served by the new public `GET /v1/room`.
- Web: the room's name, logo, description, links, colours, fonts, felt and
  stylesheet from `GET /v1/room`, cached for the next visit; the logo is also
  the favicon and the card back.

### Changed

- Web: the table's action dock has one height in every state, so the felt
  no longer jumps between watching, buying in, waiting and acting. Bet
  sizing, the buy-in amount, top-ups and sign-up open in a tray over the
  felt; on wide screens and phones held sideways sizing sits inline. Raise
  gets the widest button and names its amount; keyboard focus goes to
  Check/Call, never to Fold.
- Web: a seat is one pill with the avatar inside it, the name and stack
  beside it and the turn timer along its edge, at every seat size; the
  hero's plate shows their name with the hand strength above the cards.
- Web: the centre of the felt shows the room's mark, name, site and "Powered
  by NLH", scaled to the space between the seats, so it never crosses the
  rail on short screens; waiting messages moved from the felt to the dock.

## [0.4.2] - 2026-12-08

### Fixed

- Web: the tournament page's back control is a labelled "All tournaments"
  button again instead of a bar across the page.
- Web: the winner banner on the felt wraps inside the board instead of being
  cut off under the side seats, and long hand names at showdown wrap inside
  their seat instead of running off the screen.

### Changed

- Web: cashier history and recent deposits show short dates ("Today,
  3:59 AM", "Dec 7, 4:08 AM"; the year only for other years) on their own
  line, so rows no longer wrap or cut the time.
- Web: when lobby filters hide every game or tournament, the empty panel
  offers "Clear filters".
- Web: the "Check/Fold" pre-action fits on one line like its neighbours; on
  wide screens the size and status filter keeps its natural width.

## [0.4.1] - 2026-12-08

### Fixed

- Web: the profile and cashier scroll again and show every block in full in
  both themes. Page panels shared the `.card` class with playing cards, which
  gave them the card face's colour and clipped them to the screen height;
  playing cards are now `.pcard`.
- Web: the token picker no longer shows its search hint over the chosen
  token.

### Changed

- Web: one layout rhythm on every page: full-width blocks (the withdrawal
  form included), one panel padding and gap, three button heights so buttons
  side by side match, room between a form and its main action, and 16 px
  inputs so phones do not zoom on focus. Text uses the system UI font, which
  centres labels in buttons.
- Web: skeletons shaped like each screen: the first paint, lobby tiles,
  the game pane, the tournament page, every cashier tab, the profile and the
  table.
- Web: empty lists (cashier history, deposits, lobby filters with no match)
  fill their panel and centre the message.
- Web: lobby tiles in a row have the same height, and long network names stay
  on one line; table size and tournament status filters are a single
  segmented control; network filters show their counts as badges.
- Web: cashier tabs always fit on a phone (icons above labels on narrow
  screens); profile buttons share one size and the theme, deck and amount
  pickers span the card.
- Web: clearer dark and light themes: higher-contrast text, a dedicated
  gold text colour that stays readable on the ivory theme, gold selection
  states for chips and presets, and a neutral disabled main button.

## [0.4.0] - 2026-12-07

### Added

- Fair play, configured in `[fair_play]`: `max_cash_tables` caps the cash
  tables one account plays at once (`409 table_limit`); `rathole_secs`
  makes a player who left a game return with at least the chips they left
  with; `one_address_per_table` keeps accounts from the same client address
  apart at a cash table and in a tournament (`409 same_address`). Quick seat
  skips tables that would break a rule. See the Fair play section of the
  games guide.
- The cash table view has `buy_in`, the viewer's allowed buy-in range
  (including the anti-ratholing minimum).
- `GET /v1/me` and the `account` topic list the account's active `games`: the
  cash tables it sits at and the tournaments it is registered in or still
  playing. The topic is also published when only that list changes (start of
  a tournament, table moves, eliminations, a seat set to leave).

### Changed

- Tournament table revisions only grow, like every other revision: a table's
  revision is the tournament revision at which its view last changed, so
  clients can drop views older than the one they show.
- The web client is a new poker room: no header and no modals, a floating
  dock (a rail on wide screens), lobby tiles that open in place, an
  art-deco casino floor in dark and light themes, four felt colours, the
  room's mark on the felt and the card backs, and a one-screen table with
  collision-free seats for 2 to 9 players, bet presets, pre-actions, a shot
  clock, turn alerts, keyboard shortcuts, hand strength and a multi-table
  switcher. Buy-in, top-up, sign-up and leaving happen inline. The cashier
  has searchable, virtual balance lists across networks, QR deposit
  addresses and inline withdrawals.

### Fixed

- Web client: a tournament table no longer keeps an outdated view (and hides
  the action buttons) when its updates arrive out of order; a new account's
  key is shown before the app switches to it.

## [0.3.0] - 2026-12-07

### Added

- `GET /v1/games`: the cash games, tables grouped by asset, preset, size and
  stakes with table, player and free-seat counts. The `lobby` WebSocket topic
  carries them as `games`, so lobbies scale to any number of tables.

### Changed

- The web client is redesigned as a poker room: mobile first, dark and light
  themes, a casino-floor background and the brand on the felt. The table
  screen fits one viewport with collision-free seat placement for 2 to 9
  seats, a fixed action dock with bet sizing, and seat-tap buy-ins. Networks,
  tokens and tables are chosen with chips and searchable virtual lists instead
  of `<select>`, so thousands of tokens and tables stay usable.

### Fixed

- Web client: a table push older than the state on screen no longer replaces
  it, so the buttons of a fresh join or action appear without a reload;
  tournament players follow their table when the tournament starts, when they
  are moved and when they are knocked out.

## [0.2.0] - 2026-12-07

First public release.

### Added

- Several EVM chains at once (`[[chains]]`, for example Base and Arbitrum). Every
  on-chain asset names its `chain`; the same token on two chains is two assets
  with separate balances. One Payroof deposit address per account serves every
  chain, and `GET /v1/deposit-address` lists the chains and their assets.
- One payout worker per chain, all signing with the same hot wallet and keeping
  an independent nonce sequence per chain. Withdrawals carry their `chain_id`.
- Per-chain payout fees (`max_fee_per_gas_gwei`, `priority_fee_gwei`) in gwei
  with up to 9 decimals, for L2s whose fees are a fraction of a gwei.
- Gas limits follow `eth_estimateGas` plus 25% when that is above the configured
  minimum, so plain transfers succeed on Arbitrum, which charges L1 data as gas.
- `server.trusted_proxies`: behind a reverse proxy, rate limits apply to the
  client named in `X-Forwarded-For` instead of the proxy.
- Multi-asset accounts: play chips, native coins and ERC-20 tokens, each with a
  configurable chip unit. Deposit remainders are recorded as dust.
- Deposits credited from signed Payroof `confirmed` webhooks with exactly-once
  receipts.
- Hot-wallet payouts that persist signed EIP-1559 transfers before broadcast,
  re-broadcast after restarts, wait for confirmations and refund reverted
  transfers; automatic withdrawal of cash-outs and tournament prizes.
- Self-running cash tables: automatic dealing, leaving mid-hand, timeouts that
  remove absent players, and random quick-seat matchmaking.
- Multi-table tournaments with random seating, time-based blind levels,
  independent tables and rebalancing, plus recurring lobby templates.
- House revenue: cash-game rake, tournament fees and withdrawal fees, booked in
  an append-only revenue ledger and reported per asset.
- WebSocket push of table, tournament, lobby and account updates.
- Optional CORS allow-list (`server.cors_origins`) for browser front ends.
- An admin treasury report that checks the ledger invariant per asset.
- A static `FROM scratch` Docker image, a Docker Compose end-to-end simulation on
  Anvil and Payroof, and a VitePress documentation site.
- The end-to-end harness's `bootstrap-payroof` works against HTTPS Payroof
  deployments.

[0.5.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.5.0
[0.4.2]: https://github.com/NLH-rs/NLH/releases/tag/v0.4.2
[0.4.1]: https://github.com/NLH-rs/NLH/releases/tag/v0.4.1
[0.4.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.4.0
[0.3.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.3.0
[0.2.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.2.0

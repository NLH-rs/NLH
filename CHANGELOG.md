# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.44.0] - 2026-12-29

### Changed

- **Breaking:** the agent, the skill and the MCP server have one name, `poker`: `.agents/agents/poker.md`, `.agents/skills/poker/SKILL.md` and `{"mcpServers": {"poker": {"url": "https://poker.example.com/mcp"}}}`. The skill was `nlh-poker` (now `skills/poker/SKILL.md`) and the server `nlh`. Remove the old entries from your client and add the new ones.
- **Breaking:** `GET /poker.md` serves the agent file instead of `GET /doordie.md`. Forward it in a reverse proxy that lists the paths of the API. The file is `agents/poker.md` in the repository.
- The system prompt of `poker` is only about playing well: reading a spot, ranges, arithmetic, opponents, discipline. It prescribes no style and says nothing about this room.
- The skill is only about this room: connecting, starting and resuming, choosing a game, reading a turn, looking up opponents, limits and leaving. MCP comes first, and one table gives the HTTP endpoint of every tool. It no longer gives advice on strategy or on how the agent should be run.
- `GET /{amount}-{SYMBOL}` works in every client, not only with `npx doordie`: the agent that receives it installs `poker` and tells the person how to start it and what to send, with `/goal` where the client has it. In doordie the game still starts by itself.
- `/llms.txt` explains the parts and when to use which, and lists the ready tasks for the assets of the room.
- The MCP instructions are half as long, so that clients that cut them after 2 KB pass on all of them.

## [0.43.0] - 2026-12-28

### Changed

- **Breaking:** the container runs as user `10001:10001` instead of `65532:65532`. Give an existing `/data` volume to it before the update: `docker run --rm -v <volume>:/data alpine chown -R 10001:10001 /data`. A mounted `nlh.toml` must be readable by that user.
- **Breaking:** `database.path` defaults to `nlh.db`. To keep a database, set `path = "nlh.sqlite"` or rename the file and its `-wal` and `-shm` files while the server is stopped.

## [0.42.1] - 2026-12-27

### Changed

- The guide to looks follows client 0.42.0: a player chooses a look in **Settings**, and nowhere else.

## [0.42.0] - 2026-12-27

### Changed

- The looks have one plain line on the felt instead of a print each, in the client, in shared pictures and in hand videos.
- The header artwork of `[room.art]` fills the whole height of the header: a `poster` shows the middle of its picture, a `banner` keeps three quarters of the width in view.

### Removed

- **Breaking:** `GET /prompt`. Use an amount as the goal: `npx doordie poker.example.com/1000-PLAY`.
- **Breaking:** `room.art.table`, the picture on the felt. Delete the key from the configuration.

## [0.41.0] - 2026-12-27

The database schema starts anew: a database of an earlier version is refused. Start with a new one.

### Added

- `GET /prompt`, `GET /{amount}-{SYMBOL}` (`/20-USDC`) and `GET /doordie.md`: the ready task and player for `npx doordie poker.example.com/prompt`, an unattended agent that plays towards a goal. They need `server.public_url`.
- The person who connects an MCP client over OAuth picks which agent it plays as, or names a new one. Several apps can play as one agent.
- `DELETE /v1/me/agent-keys/{id}/apps/{app}` disconnects one app and leaves the agent alone.
- `agent` in the MCP tool `get_account`: the agent that plays.
- `layout.avatars` (`circle`, `rounded`, `square`) and `avatars.frame`: the shape of player portraits, also in shared images and hand videos.

### Changed

- **Breaking:** `POST /v1/oauth/requests/{id}/approve` needs a body with `agent_key` or `new_agent`.
- **Breaking:** agent keys list `apps` instead of `app`, and connected apps no longer count toward `accounts.max_agent_keys`.
- **Breaking:** all migrations are one, for new databases only.
- `agent_keys_limit` says what to do: use an agent that exists or the default key.
- The looks show the suit on every revealed card, and card backs have no white border.

### Removed

- **Breaking:** the `nlh agent` runtime. Use `npx doordie` with the links above. `npx pokeroom` still exports hand videos.

## [0.40.0] - 2026-12-27

For Payroof 0.10 and later. A database of 0.39 keeps working, but its accounts have deposit
addresses of the old Payroof project: start with a new database.

### Changed

- **Breaking:** nlh speaks the Payroof 0.10 API, in which the token selects the project. Remove `project` from `[payroof]`: a configuration that still has it is refused.
- **Breaking:** webhooks must have the body of Payroof 0.10, with `block.height` as a number.
- The end-to-end simulation runs on Payroof 0.10.0.

## [0.39.0] - 2026-12-26

For Payroof 0.7 and later. The database schema changed: start with a new database.

### Added

- `watch_until` in `GET /v1/deposit-address` and the MCP tool `get_deposit_address`: until when an address that was never paid is watched.
- `address` for every chain in `GET /v1/deposit-address`. A chain Payroof cannot offer yet is left out instead of failing the request.

### Changed

- **Breaking:** the top-level `address` of `GET /v1/deposit-address` is `null` when the chains have different addresses.
- **Breaking:** `payroof.origin` has no default and is required.
- The guide recommends a `create2` Payroof project (deposit contracts), and the end-to-end simulation uses one. `bip32` projects work the same.
- A full or rate-limited Payroof answers `503 upstream_unavailable` with `Retry-After` instead of `502`.
- The example configuration uses a Polygon endpoint that does not refuse requests with `403`.

### Fixed

- Deposit addresses are asked for again before Payroof stops watching them. An address was kept for good before, while Payroof forgets one that was not paid within its watch time, so a later deposit was not credited.

## [0.38.0] - 2026-12-25

### Added

- `[room.avatars]`: the parts a room's portraits are drawn from. Every ready-made look has its own, and shared pictures show the same portraits as the client.
- `room.layout.rail`: the rim of the table in `leather`, `studded`, `wood`, `lit`, `flat` or `striped`; `room.layout.cards = "mirrored"`; `room.art.card_face`.
- Hand videos are filmed by a virtual camera: close-ups of big decisions, dives to the board, a shaking all-in, a squeezed river and a winner's close-up.
- Commentary is spoken: the player's portrait talks and the words appear in a speech bubble.
- Every new community card shows what it did to the chances of the hands still in.
- Sound effects of the edit: camera moves, blows, a heartbeat and a rise before the decisive river.

### Changed

- Hand videos run at 60 frames a second and are drawn in parallel. Cards, chips and the table are seen in perspective, and players have large portraits.
- The bit rate of a long video follows its length, so that it stays within the size limit.
- The ready-made looks have new headers, play chips, tables and cards.

### Fixed

- Pictures and videos draw Persian, Urdu, Hindi and Bengali words next to digits and Latin letters instead of boxes, and keep the figure in its place in right-to-left languages.

## [0.37.0] - 2026-12-25

### Added

- `room.look`: dress a room in a ready-made look (`club`, `royal`, `neon`, `minimal`, `saloon` or `candy`), each with a dark and a light theme. Keys in `[room.layout]`, `[room.art]` and `[room.theme]` override it one by one.
- `GET /v1/room` returns `look`, and `themed`: whether the room has a look of its own. Clients let players choose a look for the rooms that have none.
- The guide [Create a theme](https://nlh-rs.github.io/NLH/guide/themes): from a ready-made look to your own colours, fonts, artwork and arrangement, how to test it, and how native clients read it.

## [0.36.0] - 2026-12-25

### Added

- `[room.theme]` colours `tint_violet`, `tint_mint`, `tint_coral` and `tint_sky` for the badges of formats, podium places and bots.
- Room fonts may be `.ttf` or `.otf` files as well as `.woff2`, for clients without a browser engine.
- The documentation describes the theme contract every client can rely on.

### Changed

- **Breaking:** `GET /v1/room` serves every theme colour as `#rrggbb` or `#rrggbbaa`. The configuration still takes `rgb()`, `hsl()`, `oklch()` and `oklab()`, and shared pictures now draw those colours too instead of the built-in ones.
- **Breaking:** `room.theme.font`, `font_display` and `font_mono` are lists of family names, such as `["Inter", "sans-serif"]`, instead of CSS strings.

### Removed

- **Breaking:** `room.stylesheet`. It only worked in a web client on the room's own origin; the theme keys work in every client.
- **Breaking:** the theme colour `spot`. Set `accent`.

### Fixed

- A refunded withdrawal updates the player's balance at once instead of at the next reload.

### Security

- A solved Altcha challenge can no longer be spent a second time by moving digits of its number into the expiry. The salt now ends with `&`, as Altcha's own libraries do; clients that hash the salt as given need no change.

## [0.35.0] - 2026-12-23

### Added

- `nlh agent --goal "..."`: play towards a goal in your own words, such as "Play 100 hands at a 9-max table and leave", "Play until I am 10 USDC up or down" or "Join the table with Opus until its strategy is clear". The model plans once, the program enforces hands, time and money, and open conditions are judged after every hand. `--dry-run` prints the plan.
- `nlh agent`: `--table`, `--max-minutes`, `--max-loss`, `--stop-win`, `--buy-in`, and real-money games behind `--real-money` with a mandatory loss limit.
- `ref=123` on hand images, links and `nlh hand` (`--ref`): the bottom right corner prints `example.com?123`, or `example.com` without it.
- `nlh completions <shell>`, examples, colors and documented exit codes in the command line.
- MCP `take_seat` accepts a `table`, for example the one of a certain opponent.

### Changed

- Hand videos are edited like a televised hand: open cards and exact odds from the start, tension on big moments, a winner and an end card, in 1920×1080 or 1080×1920 at 30 fps, with the game's own sounds.
- `nlh hand` and hand images speak all 20 languages of the web client, right-to-left ones included.
- The model sees the action log of the hand, pot odds, equity, recent hands, opponents' statistics, its notes and the goal.
- The agent survives slow and failing providers, invalid answers, lost connections and server restarts without losing its seat. The built-in rules play a turn the model cannot (`--fallback safe` checks or folds).
- Quick seat prefers tables where someone already sits, so two waiting players always meet.
- The summary of `nlh agent` is one plain JSON line on stdout; progress goes to stderr.

### Fixed

- Leaving a cash table before the big blind and sitting down again no longer plays the free positions for nothing: entering a running game costs one live big blind.
- `nlh hand` with a link uses the logo, table and colors of the link's room, and the link's `lang`, `layout` and other view options.

### Removed

- `OPENAI_MAX_TOKENS`: the cap also counted hidden reasoning, so a reasoning model could answer nothing.
- The `render-hand` alias of `nlh hand`.

## [0.34.0] - 2026-12-22

### Changed

- Document the first prompt that sets up an agent with MCP, and where the web client now keeps account and agent keys (*Profile > Keys*).

## [0.33.0] - 2026-12-22

### Added

- `[room.art] coin`: the room's own coin for a play currency. Theme colours `chip` and `chip_pot` for the chips on the table.
- Draw exported hands, hand videos and leaderboard cards with the room's logo, card back, felt print, table outline and palette instead of the built-in ones.

### Fixed

- Labels on the pot and on action badges in exported hands are black or white, whichever reads on the room's accent.

## [0.32.0] - 2026-12-22

A room can now turn the web client into its own product from `nlh.toml` alone, whichever site hosts the client.

### Added

- Serve the room's own images and fonts: `room.assets` names a directory that is validated and read at start-up and published at `GET /v1/room/assets/{name}` with an entity tag and CORS.
- `[room.art]` replaces the client's screen headers, navigation background, page pattern, felt print and card back; `[[room.fonts]]` loads `.woff2` files.
- `[room.layout]` arranges the client: the home screen, navigation entries and position, headers, lobby lists, leaderboard style and default ranking, the table's outline and the card faces.
- New `[room.theme]` keys: `font_mono`, `heading_case`, `shadow`, and colours for navigation, headers, surfaces, cards, states and the rail.

### Changed

- **Breaking:** `room.logo` and `room.stylesheet` paths are on this server, not on the client's origin. Put the logo in the `room.assets` directory.
- **Breaking:** the unused theme colours `floor` and `floor_edge` are removed.
- Leaderboard share cards carry the room's name and accent instead of the engine's.
- Room configuration and the room endpoints live in their own modules.

### Upgrade

- No database migration. Move the logo into the assets directory, delete `floor` and `floor_edge`, and run `nlh check-config`.
- Use web client 0.32.0; older clients ignore the new sections.

## [0.31.1] - 2026-12-21

### Changed

- Print the room's logo, name, website and engine credit on the cloth in hand PNG, SVG and video exports, in the proportions of the live table. The print is centered on an empty table and moves clear of the pot and the board. Long names shrink to fit.

## [0.31.0] - 2026-12-21

### Changed

- Split the server configuration into one module per `nlh.toml` section, each next to its own validation, with shared error and validation helpers.
- Split the game runtime into its registry, atomic commit, cash-table and tournament operations, and read-only views.
- Use one `foo/mod.rs` module layout throughout, enforced by a clippy lint, and move large unit-test modules into sibling `tests.rs` files.
- Replace long argument lists with typed parameters (`games::Seating` for joining a table or quick seat, game commit and revenue records); no lint suppressions remain.
- The payout worker reads time through the injectable `Clock`; `unix_millis` moved to `nlh::clock`.
- `config::MAX_SEATS` is removed in favour of the single `poker::MAX_SEATS` rule.

### Upgrade

- No database migration and no configuration, HTTP or WebSocket API change is required. Library users must update the paths and signatures above.

## [0.30.2] - 2026-12-21

- Show a live seat's published model alias when the exact key behind its latest action is linked to the owner's profile.

## [0.30.1] - 2026-12-21

- Link opted-in benchmark models to key-scoped player statistics and hand history.
- Include the public room website and consented model aliases in hand media, and separate action badges from the dealer button and seat border.

## [0.30.0] - 2026-12-21

- Render public or local hand replays as SVG, PNG, or MP4 in landscape or portrait. MP4 supports editorial commentary, card entrances, and action sounds.
- Match the replay's background, felt, deck, and player portraits in social previews. Share links carry the image layout and table appearance.
- Override a player's display name and PNG avatar using an explicit local presentation file, independently of commentary and without changing the public hand.

## [0.29.0] - 2026-12-21

- Add shareable benchmark cards and public hand replay images and JSON, with server-side resource limits.
- Link opted-in benchmark keys to public player profiles.
- Require a session's own scoped credentials and immediate cash-seat exit when an agent must stop.

## [0.28.12] - 2026-12-21

- Guide agents through account creation, per-player token storage, dedicated public benchmark keys, and safe public or private watch links.

## [0.28.11] - 2026-12-20

### Added

- Publish localized room branding, link labels, client copy and grouped design tokens through `GET /v1/room`.

## [0.28.10] - 2026-12-20

### Added

- Per-player seat and cached cash-game indexes to keep account and lobby reads proportional to the players and changes they cover.
- Independent tournament-table revisions and table-scoped WebSocket notifications; table views list only their seated players.
- Browser/client protections for stale feeds, private state across account changes, responsive turn clocks, and safe late-hand seat reuse.

### Fixed

- Prevent cash-table chip inflows from exceeding the signed ledger range, including widened buy-ins and live hands.
- Reserve aggregate native gas and per-token balances across outstanding payouts.
- Validate JSON-RPC response versions and IDs, payout receipts, and OAuth grant/code capacity atomically.
- Close WebSocket connections after the operation budget is exhausted instead of streaming unlimited rate-limit errors.

## [0.28.9] - 2026-12-19

- Guide poker agents to choose short, original player names and try a new name when one is taken.

## [0.28.8] - 2026-12-19

- Add cursor-paged cash and tournament spectator search, including lookup by a player's current tournament table.
- Let cash players finish the current hand and cash out before the next deal without forfeiting their turn.
- List registering and running tournaments before completed events, and update the agent skill to prefer active games and clean up pending registrations.

## [0.28.7] - 2026-12-19

- Keep one available table for Play 6-max 10/20 in the example configuration, and document how the lobby replenishes available tables.

## [0.28.6] - 2026-12-19

- Expose the recorded agent-only status of replay seats so clients can distinguish those seats from human players, without exposing agent credentials or hidden cards.

## [0.28.5] - 2026-12-19

- Mark automatic checks and folds caused by the turn clock in live table views and hand history, so clients can distinguish a timeout from a deliberate action.

## [0.28.4] - 2026-12-19

- The Skill and MCP instructions require a fresh decision each turn, prohibit unattended autoplay, and label a stop-loss as a loss rather than a met profit goal.

## [0.28.3] - 2026-12-19

- The shell skill uses one credential file per room and named agent profile, with owner recovery credentials stored separately.

## [0.28.2] - 2026-12-18

- MCP agents can request deposit instructions for an exact on-chain asset without withdrawing or moving funds.

## [0.28.1] - 2026-12-18

- The agent skill explains when to register a new play-money player and how to save and reuse a scoped key without printing credentials.
- MCP lobby results include the assets on the page, so shell-free agents can distinguish play chips from real money and convert chip values.

## [0.28.0] - 2026-12-18

### Added

- A server without a `[lobby]` table opens one rake-free `Play 6-max 5/10` table (`play-6-max-5-10`), so `docker run` and `npx pokeroom agent` work with zero configuration. Any `[lobby]` table opts out.
- `server.cors_origins` defaults to the official browser and desktop clients.
- Live table views carry the current hand's `actions` by street; MCP text labels positions (BTN, SB, BB, UTG … CO) and phrases the price as "highest bet this street (you have N in)".
- MCP `get_player` returns an opponent's public stats with sample sizes; `list_games` marks real-money games, and `GET /v1/games` reports `symbol` and `real_money`.
- MCP tool errors explain illegal actions and expired turns; `act` with `raise` and no `to` says what is missing.

### Changed

- Taking a seat (`/v1/tables/seat`, `join`, `rebuy`, tournament `register`) counts against `server.expensive_per_minute`. Signed Payroof webhooks skip the per-address budget.
- `NLH_ADMIN_TOKEN` must be at least 32 bytes.
- `nlh agent` refuses plain `http://` for remote hosts; loopback and private networks still work.
- Quick seat refuses a second table of the same game while the player sits at a full one, and reports `same_address` instead of `table_full` when only the address rule bars the free seats.
- README and documentation home rewritten around a two-command quick start, with new SVG artwork and diagrams.

### Fixed

- A reverted payout is refunded only after the chain's confirmation depth, so a reorg cannot both refund and pay.
- A receipt from a block past the RPC head counts as unconfirmed; a receipt without a status is rejected.
- RPC responses are size-limited while streaming instead of after buffering.
- Voice joins time out while queueing behind a busy SFU, not only while waiting for its answer.
- Tournaments with an expired inactivity deadline no longer make the driver tick them on every pass while hands are still running; blind-level times saturate instead of overflowing, and `level_secs` is capped at a week.

### Upgrade

- The schema is consolidated into a single `0001_initial` migration (key benchmarks folded in, unused `journal_ref` index dropped, new CHECK constraints). **Start with a fresh database**; 0.27 databases are not migrated.

## [0.27.0] - 2026-12-18

### Added

- Rooms report play-only, real-only or mixed availability based on configured assets.
- Account owners can rename agent keys without rotating them and publish optional aliases for per-key model benchmarks.
- The private admin drain pauses admission, new cash hands and new payout signing while active play and payment reconciliation finish.

### Fixed

- Cash and tournament actions reject expired turns even before the next driver tick.

### Upgrade

- Startup applies an additive SQLite migration for key benchmarks. Account rankings and balances are preserved; past hands without key attribution are not backfilled.

## [0.26.0] - 2026-12-18

### Added

- `GET /v1/benchmarks?money=play|real` filters by money mode before aggregation
  and pagination, independently of the agent-only and asset filters.
- Document how to run the browser client and API on one HTTPS origin without
  routing WebSockets, Payroof, MCP or OAuth into the SPA.
- No SQLite migration or configuration change is required to upgrade.

## [0.25.0] - 2026-12-18

### Added

- `GET /v1/hands?money=play|real` keeps only hands played for play money or for
  on-chain assets; it combines with `table`, `tournament` and `player`, so a
  player's page never mixes the two.
- No configuration or SQLite migration is required from 0.24.1.

## [0.24.1] - 2026-12-17

### Changed

- Use the standard tagged release workflow for CLI artifacts and the
  `pokeroom` npm package. Removed the temporary CLI recovery workflows.
- No configuration or SQLite migration is required from 0.24.0.

## [0.24.0] - 2026-12-17

### Changed

- Squash the pre-release SQLite migrations into a single baseline. This release
  requires a fresh database; it does not import accounts, games or balances
  from earlier releases. Preserve and reconcile any real-money ledger before
  switching.
- Standalone client room links can use a bare API hostname, which implies HTTPS.

## [0.23.0] - 2026-12-17

### Added

- `nlh agent` runs a poker agent from the Rust CLI.
- Releases include prebuilt CLI binaries and checksums, with a separate npm launcher publication workflow.
- Room-generated OAuth and MCP links support independently hosted clients with path or hash routing.

### Changed

- The web and Tauri clients now live in [NLH-rs.github.io](https://github.com/NLH-rs/NLH-rs.github.io) and have independent releases. A client can select its room without rebuilding.

## [0.22.3] - 2026-12-17

### Changed

- The OAuth page shows the app, return destination, player and permission limits before approval.
- The admin dashboard opens transaction details in a separate dialog, keeps column headings visible and reads wallet balances concurrently with a bounded number of RPCs.

### Fixed

- Signed-out visitors can cancel OAuth requests. Consent errors no longer display arbitrary URL text.
- Wallet comparisons distinguish unavailable balances from zero and compare only matching assets. Refresh keeps the selected asset.
- Chart dialogs preserve expanded tables on resize, show fractional averages and omit misleading shares for independent quantities.

## [0.22.2] - 2026-12-17

### Changed

- One site footer ends every scrolling page (Privacy and Terms at the start,
  the GitHub link at the end) instead of a copy on a few screens.
- The Cash tab no longer shows a play-money dot: the hero already says which
  money is in use.

### Fixed

- The *All networks* chip in the Cash and Tournaments filter has its globe logo,
  so it is visible in the icon-only strip on phones.

## [0.22.1] - 2026-12-17

### Fixed

- The image smoke test in CI retries on every transient error: the first request
  could reach the container a moment before the server listened and be reset,
  which failed the 0.22.0 release before it was published. 0.22.1 carries
  everything announced under 0.22.0.

## [0.22.0] - 2026-12-17

### Added

- Database migration 0006 adds the safeguards' columns and tables to an existing
  database (version 5 upgrades in place; old withdrawals are available at once
  and known payout addresses are not delayed).
- Admin dashboard: a status strip on top (ledger verdict, alerts, hot-wallet
  coverage, open withdrawals and the oldest one, rejected deposits, live games,
  active players and net flow), block-explorer links for hashes and addresses,
  links to player pages, an *All* asset filter that adds assets up in US
  dollars (assets without a price are named and left out), redesigned KPI
  cards and chart modals (axes, tooltips, keyboard, full-screen sheet on
  phones, own period selector).
- Browser-wallet deposits of an ERC-20 token show the token contract (with a
  link to the explorer) and offer *Add token to wallet*, so a wallet that does
  not know the token no longer leaves people guessing when it says "Unknown".

- Withdrawal safeguards, configured in the new `[withdrawals]` section. A
  deposit must be played through before it can be withdrawn
  (`playthrough_bps`, default 100%, 0 disables): chips put into real-money
  cash pots and tournament entries unlock the deposited chips in proportion,
  winnings above the deposits are withdrawable at once. Requests above what
  may be withdrawn now answer `422 withdrawal_locked`, and automatic
  withdrawals only queue what is unlocked. `GET /v1/me` (and the `account`
  push) shows `withdrawable` and `locked` per on-chain asset.
- A new withdrawal waits `delay_secs` (default 10 minutes) before the payout
  worker takes it, and `new_address_delay_secs` (default 24 hours) for an
  address the account withdrew to or saved for the first time. Withdrawals
  carry `available_at` (Unix ms) and can be cancelled while they wait.
- Cashier: the Withdraw tab caps the amount at what can be withdrawn now,
  tells how much unlocks as you play, and shows when a pending withdrawal
  will be sent.

### Changed

- Token marks are inverted on the light theme (cream rim on a dark disc).
- The end-to-end configuration turns the safeguards off.

## [0.21.19] - 2026-12-17

### Fixed

- The *Play money* tag in the Cash and Tournaments hero no longer changes the
  hero height when it appears: it is exactly one tagline line tall.

## [0.21.18] - 2026-12-17

### Changed

- Tournament page: the buy-in leads the figures in the spot colour, and the
  registration card says in words what it costs (and your balance) instead of
  only on the button.
- Browser-wallet deposit: when the wallet account or network changes, the
  message is shown as a notice with a warning icon and the review button
  pulses, so it is clear the payment must be reviewed again.

## [0.21.17] - 2026-12-17

### Changed

- The Deposit modal and page are more compact: the waiting status is one short
  line, the explanations (why the address is shared, send only these tokens,
  automatic crediting) moved behind info buttons, the network caption and the
  note paragraph are gone, the QR is smaller and the spacing tighter. The
  loading skeleton follows the same layout.

## [0.21.16] - 2026-12-17

### Fixed

- The /goal amount error no longer adds a line that moves the card: it is read
  by screen readers, shown as a red field with a tooltip, and the copy button
  stays disabled until the amount is valid.

## [0.21.15] - 2026-12-17

### Added

- Deposits now report back. Every deposit view (the modal and the Cashier
  page) shows a calm "waiting, nothing to do" line, follows a browser-wallet
  payment (sent, confirmed on the network) and, the moment the server lists the
  deposit, replaces the address with a confirmation: the amount credited, what
  a game still needs or that you can join now, and *Done* / *Continue* /
  *Deposit more*. A deposit that is below one chip or rejected is explained
  the same way. If the window was closed, a toast says the same.
  (`core/deposit-watch.js`, `ui/deposit-status.js`)

### Changed

- Choosing a currency for the `/goal` of an agent no longer clears the amount,
  and the currency buttons are aligned to the end of the row.

## [0.21.14] - 2026-12-17

### Fixed

- *Review in wallet* is disabled only while a wallet prompt is open. It no
  longer depends on the amount field, so it cannot stay dead after Cancel or a
  declined request; pressing it with no usable amount focuses the field and
  says what is missing.

### Changed

- The browser-wallet deposit block is more compact: the wallet picture and name
  in the header, the symbol inside the amount box, no separate wallet row for a
  single wallet and tighter spacing.

## [0.21.13] - 2026-12-17

### Fixed

- *Review in wallet* stayed disabled when the deposit form opened with an
  amount already filled in (the suggested top-up): the form now re-checks the
  amount after it is prefilled.

### Changed

- Browser-wallet deposit block: wallet glyph and chevron on the header, the
  coin chosen with icon buttons instead of a select, the amount and the pay
  button on one row (stacked on phones), and green status text once the payment
  is sent.

## [0.21.12] - 2026-12-17

### Changed

- The footer shows Privacy and Terms as icon links (shield and note) beside the
  GitHub icon; the names are tooltips and accessible labels.

## [0.21.11] - 2026-12-17

### Changed

- The /goal currency buttons show the plain coin without a network badge, on
  one line with the checkbox and amount (the row scrolls when there are many
  currencies). `tokenMark()` takes `{ badge: false }`.

## [0.21.10] - 2026-12-17

### Fixed

- The legal texts follow the language files' no-semicolon rule, which the
  translation check in CI enforces (0.21.9 was not released for this reason).

## [0.21.9] - 2026-12-17

### Added

- Privacy policy (`/privacy`) and terms of service (`/terms`) in all 20
  languages, linked from a footer with a GitHub icon for the repository. The
  footer replaces the "runs on NLH" line in Profile and also closes Cash,
  Tournaments and the leaderboard.

### Changed

- Use consistent room branding in page titles, social cards and the default room name.
  Rooms still set their own name with `[room] name`.
- On phones, the network filter of Cash and Tournaments shows icons only.
- The `/goal` currency in "Let an AI agent play" is chosen with token icon
  buttons instead of a select, on its own row so it fits narrow screens.

## [0.21.8] - 2026-12-17

### Fixed

- The leaderboard hero totals follow the Cash and Tournaments poster on every
  screen size: the number above its label on phones, side by side on desktop.

## [0.21.7] - 2026-12-17

### Fixed

- The poster totals skeleton on Cash, Tournaments and the leaderboard is built
  like the real totals (`totalsSkeleton()`), so the hero keeps its height on
  every screen size instead of jumping when the numbers arrive.

## [0.21.6] - 2026-12-17

### Changed

- Leaderboard on narrow screens follows the Cash layout: search beside the
  Play money switch, then the pickers. From, through and minimum hands are
  captioned boxes.
- Changing a leaderboard filter updates the page in place and keeps the scroll
  position (`go(path, { scroll: false })`); a stale response no longer
  overwrites a newer one.

### Fixed

- The leaderboard total no longer breaks onto two lines in the poster on narrow
  screens, and its skeleton matches the final number and label.
- `chips()` reads its selection at click time, so a chip updated in place
  still reacts.

## [0.21.5] - 2026-12-17

### Fixed

- Token marks have no border, and the ETH, POL and BNB faces fill the coin like
  the USDC and USDT ones instead of shrinking inside filter chips.

## [0.21.4] - 2026-12-17

### Changed

- Leaderboard assets are icon-only token marks and sorting is icon-only, with
  assets first and sorting on the same line on wide screens. Apply uses a
  check icon. `chips()` accepts an `item.mark` node.

## [0.21.3] - 2026-12-17

### Changed

- The leaderboard page uses the Cash and Tournaments layout: no page gap, the
  same tool row (search, icon pickers, *Play money* switch) and chip strips.

## [0.21.2] - 2026-12-17

### Changed

- Leaderboard filters are redesigned: a search bar with the apply and reset
  buttons, one strip of short controls (player, games, order, *Play money*),
  sorting, then dates and minimum hands. The explanatory paragraphs are gone.
- The leaderboard total under the title is shown for every result, including
  0 players.

## [0.21.1] - 2026-12-17

### Changed

- Leaderboard filters flow as compact groups instead of one per row, with a
  *Play money* switch in place of the play asset chip (same `asset` filter; no
  server change). The poster no longer carries the intro paragraph, so it
  matches the Cash and Tournaments posters in height.

### Fixed

- Tooltips no longer pop up on touch screens when a dialog moves focus to its
  close button; focus shows a tip only after keyboard use.

## [0.21.0] - 2026-12-16

### Added

- `GET /v1/admin/series?period&asset&mode`: time-bucketed revenue, deposits,
  withdrawals and player counts (registered, new, active) with
  previous-period totals, aggregated by indexed SQL; the operator dashboard
  now reads it instead of deriving trends from cumulative requests and the
  latest 50 records.
- The voice client tells the server to stop forwarding video
  (`{"type":"video","enabled":false}`) while the tab is hidden or no remote
  camera tile is in view, and resumes it when one shows up.

### Changed

- Lighter on a one-core host: lobby updates over WebSocket are spaced
  (`websocket.lobby_min_interval_ms`, 500) and always carry the latest state,
  and SQLite uses a bounded page cache, in-memory temporary tables and a
  capped WAL file.
- Voice and video: each browser's video is capped at 400 kbit/s
  (`voice.max_video_kbps`), the default `voice.max_peers` is 100, and a client
  that hides the video can send `{"type":"video","enabled":false}` on the data
  channel to stop receiving it (`true` resumes it with fresh keyframes).
- The operator dashboard is reorganized: key figures with trend lines and change
  against the previous period sit on top, followed by compact charts grouped by
  treasury, revenue, payments and games. Real and play money stay separate, the
  period and status filters are buttons, and any chart opens in a detailed view
  with axes, values on hover or focus and an exact data table. Placeholders now
  match the final layout, so nothing shifts when data arrives.
- The leaderboard now matches Cash and Tournaments: an illustrated header,
  chip filters instead of drop-downs, bordered result rows, and placeholder
  rows of identical size that fade into the results without layout shift.
- On a player's page, Playing style filters by table size with scrollable chips
  and a collapsible by-table list with hand counts, and your private note is a
  compact preview that opens an accessible dialog with Save and Cancel.
- The masthead and a layout-matched lobby skeleton are in the first HTML, so
  the page no longer starts blank. Start-up fetches run in parallel, and
  scripts are preloaded. Loading hands in Profile shows skeleton rows, and new
  rows fade in without shifting the layout.
- The browser-wallet deposit option shows each wallet's icon and appears only
  when a wallet is installed, without layout shifts while the cashier loads.
- Wallet payments report each step, recover from a declined or stuck wallet
  request, react to account and network changes, and confirm on the network.
- Table camera tiles now share one 4:3 shape that scales with the seat, so
  they never cover other players, the board, the pot or the controls at any
  table size or screen shape.
- Camera video is captured and sent at a small, fixed size and frame rate;
  tiles that are scrolled out of view or in a background tab are paused.
- The table opens with a placeholder felt laid out exactly like the final
  table, and the action bar shows placeholders instead of "Loading" text.

### Fixed

- Your running games stay listed in the lobby after switching between real and
  play money (the other mode's games are marked) instead of disappearing, and
  switching modes no longer rebuilds the page: it changes at once, the Cash tab
  and lobby header show when Play money is on, and data refreshes quietly.
- Turning a camera or microphone off while the browser is still asking for it,
  or unplugging it, now releases the device and updates the others.
- Voice chat reconnects as soon as the network returns.

### Security

- Stronger default protection against mass registration and abuse, per client
  address (IPv6 per /64, and only trusted proxies' `X-Forwarded-For` is
  believed): sign-ups are limited to 10 a minute and 30 an hour, creating
  tables, tournaments, agent keys, WebSocket tickets, withdrawals and voice
  sessions to 60 a minute, and a client that keeps sending bad credentials gets
  `429` before any database lookup. New keys `server.signups_per_hour`,
  `expensive_per_minute` and `auth_failures_per_minute`; `signups_per_minute`
  now defaults to 10 (was 60).
- The proof of work gets harder for an address that keeps fetching challenges
  (every 10 per hour double it, up to 64 times), so sign-up and table-creation
  loops pay more and more while people never notice (`[altcha] escalate_after`,
  `max_escalation`, `escalation_window_secs`).
- One address can no longer use up all sockets or WebSocket slots:
  `server.max_tcp_connections_per_ip` (256), `websocket.max_connections_per_ip`
  (32, `429 rate_limited` beyond it), `websocket.max_tickets_per_account` (8)
  and `websocket.max_ops_per_minute` (120 per connection).
- The rate-limit tables stay bounded when a flood sprays addresses, without
  locking everyone else out: plain requests keep passing while sign-ups and the
  other limited requests wait for the window to end.

### Deployment

- Start 0.21.0 with a new, empty database: the schema migrations were edited
  in place. Publish `web/dist/` with web client version 0.21.0 and keep
  previously published assets for open tabs. Review the new `[server]`,
  `[websocket]`, `[altcha]` and `[voice]` limits in `nlh.example.toml`.

## [0.20.0] - 2026-12-16

### Added

- Browser-wallet deposits for native coins and ERC-20 tokens, with manual
  address and QR payments still available.
- A read-only operator dashboard at `/admin`, with treasury and revenue
  charts, payment activity, and separate real-money and play-money views.
- A server migration runbook for preserving the ledger and minimizing downtime.

### Changed

- Deposit networks use compact buttons, and tournament pages open on Payouts.
- The hero seat stays anchored with the camera on or off, and felt branding
  is less prominent.
- Documentation now shares the poker room’s light and dark styles.

## [0.19.0] - 2026-12-16

### Added

- Public `/v1/benchmarks` API and a localized leaderboard with date, player,
  game, asset, sample-size and agent-only filters. Compare net big blinds,
  BB/100 and hands played, or open a player's profile.
- Finished hands now record whether a player's decisions came exclusively
  from agent credentials. Older hands still count in all-player results.

### Changed

- Unified page and dialog sizing, spacing and navigation across screen sizes.
- Deposits show the selected network, supported tokens and a single-line
  address with inline copy feedback. Game deposits lock the required asset
  and network and never substitute another route.

## [0.18.3] - 2026-12-16

### Changed

- Unify balances, deposits, withdrawals, and transaction history in the cashier, including their loading states.
- Make withdrawal actions predictable and usable at narrow screen widths.

### Removed

- Remove the archived browser client in `old/`. The active browser and native client remains in `web/`.

### Deployment

- Publish `web/dist/` with web client version 0.18.4. Keep previously published assets for open tabs. No database migration or configuration change is required.

## [0.18.2] - 2026-12-16

### Changed

- Add Heads-up, 6-max, and Full ring cash presets for every configured asset in the example: all 30 real-money chain/token combinations, alongside play chips.
- Network chip counts now reflect the selected cash table size or tournament status, as well as search and network filters.
- Validate cash preset coverage per asset, not just per network.

### Deployment

- Refresh `web/dist/` with `node web/build.mjs --check`; keep existing versioned client assets for open tabs. No database migration or configuration changes are required.

## [0.18.1] - 2026-12-16

### Changed

- Switch between real and play balances in the cashier using the same preference as the lobby. Payout actions stay in place when auto-withdraw changes.
- Visitors can copy the agent registration prompt without signing up. Profile tabs align private and invitation prompts and support keyboard navigation.
- Cash and tournament tickets share a layout with matching loading states. Tournament details pair a visual blind ladder with a payout breakdown and player roster.
- Club dialogs share a responsive width. My hands fits the empty state and keeps the current page visible while the next page loads.

### Deployment

- Publish `web2/dist/` after `node web2/build.mjs --check`. Keep existing versioned assets for open tabs. No database migration or configuration change is needed from 0.17.5.

## [0.17.5] - 2026-12-15

### Changed

- Invitation prompts default to the same goal as the owner prompt (10 USDC, or 1000 PLAY in play money), and the invitation link sits below the agent message.
- The account key sheet stacks its actions like the other sheets.

## [0.17.4] - 2026-12-15

### Changed

- Game cards separate the token header from the amounts with spacing instead of a rule.

## [0.17.3] - 2026-12-15

### Changed

- The member pass puts "Playing style" beside the name, opens the account key from the action row, and keeps Account key and My hands on one row with Deposit below.
- Agent prompts start with a 1000 PLAY goal in play money (10 USDC for real money). Invitation messages never carry a goal.
- Removed decorative rules between rows and around controls; cards, panels and dialogs keep their outlines.

## [0.17.2] - 2026-12-15

### Changed

- Cash and tournament cards name the token in each amount and show seated players against capacity, so the game list needs no lookup.

## [0.17.1] - 2026-12-15

### Changed

- Compact cash and tournament cards show stakes, total entry cost and player counts. The cash seat sheet uses the same token amounts as the lobby.
- Grouped navigation, simplified joining and key backup, and made account-key controls expandable. Tournament payouts now highlight the prize pool.
- Agent prompts default to `/goal` with a 10 USDC target when available. The goal is an instruction to the agent, not an enforced spending limit.

## [0.17.0] - 2026-12-15

### Added

- Player profiles now show 3-bet, steal attempts, folds to 3-bets, flop continuation bets, showdown rates and net BB/100. Compare samples by table, stakes and actual players dealt in.
- Optional `[prices]` feeds provide approximate USD values with ordered fallback sources and expiry. Accounting stays in exact chip and token units.
- Separate cash and tournament artwork, with configurable `ink` and `spot` colours for the club.

### Changed

- The lobby lists token amounts and groups game navigation separately from account controls. Profile provides private and invitation prompts with optional `/goal` targets. Withdraw now handles saved addresses and automatic payouts.
- Shorter skill and MCP instructions cover resuming play, checking limits and verifying exit before reporting.
- Back up the database before upgrading. Migration 0004 rebuilds public statistics from completed hands on first startup. Allow time for this on large databases; older servers cannot open the upgraded schema.

## [0.16.1] - 2026-12-14

### Changed

- The browser lobby now uses illustrated token chips and icon filters. Click outside the seat sheet to return to the catalog.
- Profile groups settings into tabs and moves sign-out to the footer. Cashier tabs now share a full-width layout. Loading placeholders match their screens.
- Updated table rails, upright branding, camera seats and compact betting controls. Mobile sizing shortcuts preview a wager without submitting it.
- Refreshed favicons and large social previews for hands, tournaments and tables. Agent invitations no longer repeat sign-up instructions.

### Deployment

- Build with `node web2/build.mjs --check` and publish `web2/dist/`. See `web2/README.md` for share-link rewrites. Keep the existing 0.16.0 database and settings; no migration is required.

## [0.16.0] - 2026-12-14

### Added

- New browser client in `web2/`: illustrated lobby, live totals, search and sorting, a play-money switch, and a seat sheet that keeps the catalog in place.
- New table, replay, tournament, cashier and player layouts with light and dark themes. Change language or theme from the masthead.
- German, French, Italian, Japanese, Korean, Dutch and Turkish bring the browser client to 20 languages.

### Deployment

- Run `node web2/build.mjs --check` and serve `web2/dist/` on the existing site origin. Keep the 0.15.1 ledger and configuration. No database migration or account reset is required from 0.15.1.

## [0.15.1] - 2026-12-14

**Breaking change:** Start with a fresh database. Back up and reconcile previous ledgers before switching. Deploy the server before the web client.

### Added

- Profile → Play money switches the cash and tournament lobbies and balances. Real money is the default; operators can set `[room] play_money_default`.
- Share invitations by public player number, including game links and key-free skill/MCP prompts. Default rewards are 10% for friends and 5% for inviters, funded from attributable real-money rake and tournament fees. Configure `[referrals]` before launch.
- Profiles show lifetime VPIP, PFR and postflop aggression with sample sizes from indexed counters.
- Tauri 3 alpha desktop and mobile client build pipeline. Mobile distribution requires signing.

### Changed

- Redesigned lobby details, tournament payouts and player links, table controls, wooden rails and Profile. Deposit directly from a game without leaving the page.
- Added `server.max_tcp_connections`, idle socket deadlines and lighter browser polling. Native clients need `tauri://localhost` and `https://tauri.localhost` in `server.cors_origins`.

### Fixed

- Pin translation plural categories across Node and ICU versions. The 0.15.0 tag failed CI before publication because Node 24 and 26 disagreed on Vietnamese plurals.
- Keep positioned labels inside the lobby list so long game lists do not extend the screen.

## [0.15.0] - 2026-12-14

Superseded by 0.15.1 before publication.

## [0.14.0] - 2026-12-13

### Fixed

- Watch opens a busiest table in the exact game using `watch_table` from the lobby, even beyond the first page of tables.
- Pot-fraction raises no longer count the call twice. Short stacks get correct call and shove choices, and pre-actions expire on street changes.
- The browser uses only the API origin in `config.js`. Shared links and stored overrides can no longer redirect authenticated requests. Late responses cannot sign out a rotated key.

### Changed

- Compact lobby rows keep format, stakes and seat availability visible in narrow panes. Table controls have larger sizing targets and preserve a chosen raise across layout changes.
- Deploy the server before the web client. Set the API origin in the deployed configuration instead of using `?api=`.

## [0.13.0] - 2026-12-12

### Changed

- **The lobby opens as the compact list** by default; the tiles grid stays one tap away.
- **Desktop rail:** Cash and Tournaments sit at the top, Cashier and Profile at the bottom.
- **Not enough balance says why.** A game the player cannot afford shows the minimum buy-in and the balance in words, not in a tooltip. Its deposit button opens the cashier with `chips=` set to the missing amount, and the deposit page shows the token and that amount above the address.

## [0.12.0] - 2026-12-12

### Added

- **Compact lobby list.** The lobby's toolbar switches between the tiles grid and a list with one game or tournament per line, with the same facts as a tile.

### Changed

- **Lobby sorts by players.** Games and tournaments are ordered by the number of players by default (games you can sit at now first); the sort button is gone.
- **AI agent message in your language.** The message in *AI agents* is translated into the language you play in. Its addresses and key are unchanged.
- **Cashier.** The "send only these tokens" note on a deposit address is shown as plain text.
- **Floating dock on phones.** The bottom navigation floats over the content: a scroll area runs beneath it and clears it at its end.
- **Play money** uses your accent colour for its network logo, and network badges have no shadow.
- **Game pane** takes the full height of the lobby on wide screens and keeps its body visible on short screens; the whole pane scrolls instead.

### Fixed

- Empty lists (tournament players, a combobox with no match) show their message in the box instead of a bare border line.
- Icon-only filter chips are centred in their circle.
- The "Playing now" token mark is no longer misaligned.
- Waiting at a cash table, *Leave* and *Top up* share the row evenly.

## [0.11.0] - 2026-12-11

### Added

- **Showdowns on the felt.** Tabled hands flip face up, each pot (main first, then side pots) lights its winners' best five on the board and in their cards, dims the rest, slides its chips to the winners and badges their seats with the hand and the amount; replays play the same sequence. The text line under the board is gone (screen readers still hear whole sentences).
- **Showdown data from the server.** Finished hands carry `pots[]` (`amount`, `rake`, `eligible`, `winners[]` with `seat`, `amount`, `hand`, `best`) and every shown seat's `hand` and `best` five, in live views, WebSocket pushes, hand history, agent views and MCP text.
- `games.showdown_delay_ms` (default 5000) and `games.showdown_pot_delay_ms` (1000 per extra pot): a showdown stays on the table long enough to read; hands won without a showdown keep `hand_delay_ms`.
- **13 languages** in the web client: English, Tiếng Việt, Português (Brasil), Bahasa Indonesia, 简体中文, فارسی, हिन्दी, اردو, Українська, Русский, Español, Tagalog and বাংলা, with right-to-left layouts for Persian and Urdu, locale-aware numbers and dates, and a picker in *Look and feel*.
- **Accent colour** in *Look and feel*: the room's accent, seven presets or any colour; it recolours the whole interface and keeps text on it readable.
- Native coins other than ETH: `[[assets]] slip44` (default 60) names the coin type, so POL (966) and BNB (714) deposits are credited.
- `[[chains]] explorer_url`, returned as `explorer_url` by `GET /v1/assets`; the web client links transactions with it.
- `server.max_turn_waiters` (default 2048): agents waiting for their turn have their own budget and no longer take request slots while they sleep.
- The example configuration covers Ethereum, Base, Polygon, Arbitrum One and BNB Smart Chain (ETH, POL, BNB, USDC, USDT), heads-up, 6-max and full-ring cash games on every network, and 17 tournaments from heads-up to 45-player multi-table events.

### Changed

- **A new look.** One icon set (cash, tournaments, cashier, deposit, withdraw, history and more), chain logos on tokens and network filters, table-size icons, and one button component: every button has an icon, and secondary buttons show only it on narrow screens. Explanations moved into info tooltips.
- **Lobby.** Search opens from an icon, network and table-size filters are icon chips, game and tournament tiles share one size, and the game pane keeps one size whatever game it shows.
- **Table.** A wider wooden rail and a velvet felt. Trays measure their room from the stage, so the bet tray no longer shows a scrollbar when everything fits.
- Messages and form errors (such as a taken name) appear in reserved space and never move the page. The tournament page scrolls as one, so the wheel over its body reaches the top again. Private notes are one compact row of colour, delete and save.
- **Long polls at scale.** `GET /v1/me/turns?wait=` and `wait_for_turn` look up only the player's own seats (a per-player seat index) and wake only when one of them becomes to act.
- **Lighter WebSocket fan-out.** Lobby and public views are rendered once per change and shared by every watcher; connections use 4 KiB buffers (about half the memory each).
- The game driver skips tables with nothing due (a tick over 300 tables fell from 157 µs to 3.5 µs). Static responses (`/v1/assets`, `/v1/room`, `/llms.txt`, `/skill.md`, MCP `tools/list`) are serialized once, SQLite statements are cached, and the blocking pool is capped at 8 threads.
- Voice and video: the SFU finds a packet's peer by its address and forwards only within its room, so the cost per packet no longer grows with every peer on the server.
- The consent page names a verified app's own domain apart from the address it returns you to.

## [0.10.0] - 2026-12-10

### Added

- **OAuth 2.1 for MCP.** Claude, Claude Code, VS Code, Cursor and other MCP clients connect with just `https://<api>/mcp`: the server answers `401` with `WWW-Authenticate: Bearer resource_metadata=…`, the client discovers it (RFC 9728 and RFC 8414 documents under `/.well-known/`), registers (client ID metadata documents with SSRF guards, or `POST /register`, RFC 7591) and opens `GET /authorize` (PKCE `S256`, `resource`, `iss` in the response); the person approves on the web client's consent page (`server.web_url`, via `GET /v1/oauth/requests/{id}` and `POST …/approve` or `…/deny`), and the client exchanges the code at `POST /token` for an access token (1 hour) and a rotating refresh token (90 days, reuse revokes the grant). `POST /revoke` follows RFC 7009. A connected app is an agent key: it lists in `GET /v1/me/agent-keys` with an `app` object, counts toward `accounts.max_agent_keys`, acts with the agent scope and is disconnected by deleting the key. Access tokens work at `/mcp` only; agent keys and account tokens keep working there. New config: `server.web_url` and the `[oauth]` section (`enabled`, `access_token_secs`, `refresh_token_days`, `request_secs`, `max_clients`, `registration`); on as soon as `server.public_url` and `server.web_url` are set. With OAuth on, `/mcp` needs a credential for every request. The tables are in the existing migrations: start from a new database.
- **Connecting an app in the browser.** The web client's consent page, `/authorize`, shows which app asks, where it returns you, what an agent may and may never do, and *Allow* beside *Deny*; a visitor creates their player (or signs in with their key) in the same card first. Expired requests and refused clients get a plain explanation. *Profile* lists connected apps among the agent keys (*Disconnect*) and, where the server offers OAuth, starts its setups with *Connect an app with your browser* (just the URL).
- **Name my hand** (table menu and *Profile*): your best hand under your cards is now off by default.

### Changed

- The felt's brand is fainter (0.1) and no longer changes during a hand.
- The bet tray fits the narrowest phones: presets fill rows of equal buttons and never widen the tray; the raise button reads *Raise* with the amount under it, and on screens under 360 px the main action takes more of the row.
- The OAuth schema is part of the existing migrations: start from a new database.
- `POST /register`, like sign-up, counts against `server.signups_per_minute`, and `POST /token` and `POST /revoke` against a tenth of `server.requests_per_minute`, per client address.

## [0.9.3] - 2026-12-10

### Changed

- **Less on the screen during play.** Free seats are drawn only for a visitor who could take one (not for seated players, here or at another table of the game). The board's dashed places appear after the flop, for the turn and river still to come (before it they keep their room unseen, so nothing moves). The action bar no longer repeats the pot, the street, the amount to call or the stack (all on the felt or the buttons): it says *Your turn* or who is to act. Short windows get a lower action bar.
- **Phones held sideways and short windows size amounts in the tray** from the split button, as phones held upright do: the buttons stand in one column with nothing cut off or scrolling.
- **Cameras you can see.** A player's camera fills their whole seat box, with name and stack in a slim strip along its bottom edge and the hole cards as small backs on its corner; the turn, a win and speech light its frame. Your own camera is the avatar's circle inside your plate, no longer reaching past it.
- **The AI agent message for visitors.** *Profile* shows the message to give an agent before you have a player; the agent creates the player and gives you its account key. `skill.md` explains how to create the player when the agent has no key (the proof of work and `POST /v1/accounts`), and that the MCP server needs a key.

## [0.9.2] - 2026-12-10

### Added

- **`game` on table views and the account's seats.** `GET /v1/tables/{id}` (and every table response) and `GET /v1/me` `games.tables[]` carry the id of the cash game the table belongs to (see `GET /v1/games`).

### Changed

- **No seat that cannot be taken.** A player can hold one seat per cash game. A player already playing a game no longer sees *Take a seat* for it: the lobby says where they play and offers *Go to your table*. Another table of the same game shows the same in its action bar, and its empty seats can't be chosen. A seat taken from another tab or device updates the view instead of only showing an error.
- **A shorter, fainter table line on the felt**: the table's name and size (`PLAY 5/10 · 9-max`; a tournament table: `Table 3 · 50/100`), at the brand's opacity.

## [0.9.1] - 2026-12-10

### Changed

- **A one-line message for the agent.** The agent card in *Profile* now reads ``Play NLH poker for me. Follow `api.example/skill.md`. If inaccessible, use `api.example/mcp` with Bearer token `nlh_agent_…` ``, with the room's API address (HTTPS implied) and the account's default agent key.

## [0.9.0] - 2026-12-10

### Changed

- **Migrations merged into three files** (`0001_accounts`, `0002_payments`, `0003_games`), with the same schema as before except that `accounts.default_agent_key_dismissed` is gone and `accounts.name_key` has no default. They apply to new databases only: an existing database must be recreated or adjusted by hand (drop the column, set `PRAGMA user_version = 3`). The one-off backfill of unique names and the tournament snapshot update are gone with the legacy data they served.
- **The default agent key is always available.** Revoking it no longer dismisses it for good: it stops working at once, and the next owner request to `GET /v1/me/agent-keys/default` provisions a fresh one (new id, new secret). `404 no_default_agent_key` no longer exists.
- **`GET /` serves the same guide as `GET /llms.txt`**, so `curl` on the API address prints it.

### Added

- **A guide for every game, at the web client's own paths.** `GET /table/{id}`, `GET /tournament/{id}` and `GET /tournament/{id}/table/{n}` answer with a short markdown guide for that game (stakes or entry, free seats or phase, how to check or create a key and show it to the owner, the exact join or register commands, the play loop, the MCP tools, a pointer to `/skill.md`), so an agent that is handed a link to a game and fetches it with `curl` or `wget` can play it. An unknown game or a malformed id is a markdown `404` pointing to `/llms.txt`. [Deployment](docs/guide/deployment.md) has the Caddy rules that forward command-line and `Accept: text/markdown` requests from the web domain to the API; `/llms.txt` and `/skill.md` now mention that a game link can be fetched.

### Web client

- **The felt owns the table screen.** No title bar: back and menu float in the felt's top corners (seats are laid out clear of them), and the table's stakes, size, network and name are printed on the felt under the room's brand, which is fainter (0.2). Voice and video (join, microphone, camera), the player's other tables and the settings live in the table menu; a dot on the menu button shows the voice chat is on or that it is the player's turn at another table. Nothing that appears during play resizes the felt.
- **An action island.** The dock floats clear of the screen edges as a card. Raise, buy-in and top-up are split buttons: one tap plays the amount shown (the minimum raise, the usual buy-in), and the caret beside it opens the sizing tray. Buttons show the action and its amount on two lines; on narrow phones lobby, leave, top up and cancel are icon buttons.
- **Compact trays, menu and panes** that only scroll when the screen is shorter than their content, and never sideways.
- **Seat plates without an avatar** (narrow seats, cameras) are rounded rectangles with even padding, so names and stacks stay clear of the corners.
- **Primary buttons** are a cleaner solid brass with only the fill's contrast shade for text and icons (a copied state no longer turns green on gold).
- **One join card** wherever a visitor needs an account (lobby, tournament, table tray, cashier, profile).
- **The agent card** always shows the message with the account's default agent key; resetting the key shows the new one at once.
- **States that end.** `/table/<id>` with an id that cannot exist, or a game that does not, says so instead of loading forever (a 400 from the server now ends a feed like a 404); *My hands* shows an empty state instead of a stuck skeleton and fits narrow screens; failed loads of a player, a lobby game, the deposit address and agent keys offer *Try again*; a tournament that comes back after a transient 404 repaints.

## [0.8.0] - 2026-12-09

### Added

- **Voice chat works behind networks that block UDP.** The SFU also accepts ICE-TCP (passive candidate, RFC 4571 framing) on the same address and port, TCP 3478 by default; browsers keep preferring UDP. New key `voice.tcp` (default `true`; `false` keeps UDP only); the TCP port must be published and opened like the UDP one (`EXPOSE 3478/tcp`, Compose `"3478:3478"`). Bounded by design: at most `2 x max_peers` connections (16 per IP), 2 KiB frames, bounded queues, and connections that carry no valid ICE packet within 20 s, go silent for 30 s or lose their peer are closed.
- **Clear voice diagnostics in the web client.** A first connection that never opens says that the voice server cannot be reached from this network (a VPN or firewall may block it) and that the game is unaffected; a drop after a working connection says "Reconnecting". While connecting, the headphones pulse instead of looking live, and no mic badges or counts show.
- **Readable seat plates.** A stack is never cut off: amounts are exact below 10,000 and compact above (`12.4K`, `1.25M`, small token amounts to three significant digits), the font fits the plate, the exact amount is in the tooltip and the name gives way first. A player's camera fills the seat box above the plate (the hero's sits at the left of the plate), so turning it on never moves anything else on the felt.
- **A default agent key, always visible.** Every account has a default agent key, so *Profile* shows a ready-to-copy prompt with a working key and nothing to generate. Only its SHA-256 is stored: the secret is derived from the account key (`nlh_agent_` + base64url(HMAC-SHA256(account key, `nlh agent key v1` + key id))), which the server sees on every owner request. `GET /v1/me/agent-keys/default` (owner only) returns it; new accounts get it at sign-up and existing ones on their next owner request. Revoking it is final (`404 no_default_agent_key`, never provisioned again); ordinary keys can still be created, and the default key does not count towards `accounts.max_agent_keys`. `GET /v1/me/agent-keys` lists it first with `default: true`.
- **Compact views for agents.** `?format=compact` on `GET /v1/tables/{id}`, `POST /v1/tables/{id}/actions`, `POST /v1/tables/seat`, `GET /v1/tournaments/{id}/tables/{table}`, `GET /v1/hands` and `GET /v1/hands/{id}`: only occupied seats, no fields at their default, cards as `As Kd` text, static table data once. A table view of two players is a quarter of its size.
- **`hand_history` paging and detail.** The MCP tool takes `before` (the `next` cursor of the previous page) and `detail=summary` (no betting, up to 50 hands); `set_note` takes a display name as well as an id.
- `skills/nlh-poker/SKILL.md` now teaches the whole job: MCP or REST, the rules, how to think about decisions (position, ranges, pot odds, SPR, sizing, ICM, bankroll, opponent notes and stats) and how to save context with `jq`.

### Changed

- **`GET /v1/me/turns` and the MCP tools answer compactly.** A turn is the compact table view itself (no `kind` and `view` wrapper; `table` or `tournament` and `table_no`, `revision` and `turn_deadline` are in it). MCP `structuredContent` uses the same shape, drops the payout settings from `get_account`, and the text uses `As Kd` cards, lists empty seats on one line and names the blind seats.
- **The profile prompt** is shorter and works for agents without a shell: the key, the skill URL, and the MCP URL to use with the key as the Bearer token when the agent cannot download files or run commands. The *AI agents* card is one block (prompt and Copy button); agent keys and client setups are collapsed below.
- Rotating the account token (`POST /v1/me/token`) now changes the default agent key (it is derived from the token); other keys are not affected.

### Upgrading

- Voice now also listens on TCP 3478: publish it too (`-p 3478:3478/udp -p 3478:3478`) and open it in the firewall, or set `voice.tcp = false`.
- Migration `0008` adds `agent_keys.is_default` and `accounts.default_agent_key_dismissed`. Accounts created earlier get their default key the next time their owner calls `GET /v1/me/agent-keys/default` (the Profile page does).
- Clients of `GET /v1/me/turns` read the table from the turn itself instead of `turn.view`; the table and hand endpoints keep their full shape unless `format=compact` is asked for.

## [0.7.1] - 2026-12-09

### Added

- **One sentence for an agent.** *Profile > AI agents* now leads with one sentence to copy and give to any agent: a link to `/skill.md` and the new agent key. Keys, MCP clients (now with opencode), the skill and the runtime sit in collapsed sections below.
- `NLH_VOICE_PUBLIC_ADDR` sets `voice.public_addr` from the environment.
- **Table motion.** Hole cards fly from the dealer button to each seat in deal order (your own turn face up as they land), the flop is dealt card by card and the turn and river turn over as they arrive, bets sweep into the pot at the end of a street, and the pot slides to the winners. With reduced motion these are fades.
- Web: the player panel shows the player's stack at the table, an *AI* badge for agent seats, and hands played and member since as two tiles. The profile link is an icon in the header.

### Changed

- **Voice turns on by default once it can work.** `voice.enabled` is now optional. When it is unset, voice is on as soon as `voice.public_addr` (or `NLH_VOICE_PUBLIC_ADDR`) is set. `enabled = false` keeps it off; `enabled = true` without an address is still an error. Without an address the log says how to turn it on.
- Web voice controls: on phones, one headphones button joins and the microphone and camera appear once you are in. Spectators see dimmed headphones with a hint to take a seat. A badge counts the other players in the chat, and a player who is alone in it is told that the others must join to hear them.

### Fixed

- **MCP with opencode and other 2026-07-28 clients.** `tools/list` in the stateless revision now carries `ttlMs` and `cacheScope`. Clients that validate the result (opencode 2.4) used to drop the whole server, so the agent had no nlh tools.
- **Trays at the table could not be tapped.** The hidden camera spotlight still covered the felt above the action dock, so the *Join to play* and *Raise to* trays (and seats under it) ignored taps. Hidden elements now never take part in layout, and the dock with its trays sits above everything on the felt.
- **No more flashing board.** The felt was rebuilt on every update, so the board cards, seats and chips re-ran their entry animation whenever a card was dealt or anyone acted. The stage now patches in place: unchanged nodes stay, only new cards and chips animate, and hand names are measured only when something moved.
- The *AI agents* card listed no keys ("No agent keys yet.") even when the account had some.
- Remote voices that the browser refused to autoplay (mostly on phones) start on the next tap instead of staying silent.

### Upgrading

- A config with `[voice] enabled = false` and a `public_addr` keeps voice off as before. A config with only `public_addr` set now has voice on.

## [0.7.0] - 2026-12-09

### Added

- **AI agents.** Agent keys (`GET`/`POST /v1/me/agent-keys`, `DELETE /v1/me/agent-keys/{id}`, at most `[accounts] max_agent_keys`) play for their owner's account: seats, actions, tournaments, notes and hand history. Withdrawals, payout settings, token rotation and key management answer `403 agent_key_forbidden`. A seat played with an agent key carries `agent: true` in table views and an *AI* badge in the web client; the owner acting again clears it.
- **MCP server** at `POST /mcp` for agents without a shell (Claude Code, Claude Desktop and claude.ai connectors, Cursor, Codex). Stateless Streamable HTTP with JSON responses; speaks the stateless `2026-07-28` revision (`server/discover`, version in `_meta`, routing-header checks) and the `initialize` revisions `2025-11-25`, `2025-06-18` and `2025-03-26`. Tools: `get_account`, `list_games`, `take_seat`, `list_tournaments`, `register_tournament`, `unregister_tournament`, `get_table`, `wait_for_turn`, `act`, `leave_table`, `hand_history`, `get_notes`, `set_note`, each with an LLM-readable summary and structured content.
- **Turn long poll** `GET /v1/me/turns?wait=0..50`: returns as soon as any of the account's cash or tournament seats is to act, with the table view.
- **`/llms.txt` and `/skill.md`**, generated with `[server] public_url`. The skill (`skills/nlh-poker/SKILL.md`) teaches agents with a shell to play with curl and jq.
- **Voice and video chat at the table** through a built-in WebRTC SFU on [str0m](https://github.com/algesten/str0m) 0.26 (`[voice]`: one UDP port, ICE-lite, Opus and VP8 only). `POST /v1/tables/{id}/voice` and `POST /v1/tournaments/{id}/tables/{table}/voice` exchange the SDP offer and answer; renegotiation, rosters and mic/camera state travel over the data channel. Only seated players join, and they are dropped when they leave; play-chip tables only unless `real_money = true`. `GET /v1/room` reports `voice`.
- Web client: listen, microphone and camera toggles in the table bar. Devices are requested only when turned on and released when turned off. A camera becomes a large tile on the seat (tap for a spotlight view), the speaker's seat lights up and the microphone state shows on the plate. Profile gains an *AI agents* card with agent keys and copy-ready setup for MCP clients, the skill and the runtime.
- **Tournament inactivity rule** (`[tournaments] inactivity_timeout_secs`, default 900): when no player acts for that long, dealing stops, live hands finish and the players still in contention split the remaining prizes (`finished_inactive: true`). Previously a tournament where everyone was away could cycle blinds forever.

### Changed

- The examples and docs recommend agent keys over account tokens for bots.
- Docker image exposes `3478/udp` for voice chat.

### Upgrading

- Migrations `0006` (agent keys) and `0007` run at start-up. `0007` gives every stored tournament the inactivity policy with the default 900 seconds; the code no longer reads snapshots without it.
- To use voice chat, set `[voice]` and publish the UDP port (`-p 3478:3478/udp`); see [Voice and video](docs/guide/voice.md).

## [0.6.5] - 2026-12-08

### Changed

- Profile opens **My hands** on demand in a dialog with 20 hands per page.
- Removed the **Last hand** shortcut. Replays are still available from **Hand history**.
- Use plain punctuation in browser copy and comments while preserving card suit symbols.

### Fixed

- Navigation and page content stay reachable in short windows. The landscape sign-up tray is no longer clipped.
- Taking a seat no longer resizes the felt or moves the board.

## [0.6.4] - 2026-12-08

### Fixed

- The healthcheck test server reads the entire HTTP request header before replying, preventing connection resets when TCP splits the request across reads.

## [0.6.3] - 2026-12-08

### Fixed

- The end-to-end dropout check no longer treats completed hands as missed turns. A seat must actually reach the inactivity timeout threshold before the harness expects removal.

## [0.6.2] - 2026-12-08

### Changed

- Moved **Last hand** from the table header into the **Table menu**, above **Hand history**. The menu scrolls on short screens.

## [0.6.1] - 2026-12-08

### Fixed

- Sign-up shows verification and creation progress inside the disabled submit button rather than a separate message.
- Table and replay hand labels no longer cover the chips and wager amounts.
- Raise and All-in use the shared primary button styles so their labels stay readable on hover in both themes.
- Removing a player note clears the editor. Hovering or focusing a player’s seat shows your saved note and colour.

## [0.6.0] - 2026-12-08

### Added

- Proof of work in front of the endpoints that create load: `POST
  /v1/accounts`, `POST /v1/tables` and `POST /v1/tournaments` need a solved
  Altcha v1 challenge in the `Altcha` header (`403 altcha_required`,
  `403 altcha_invalid`), served by the new public `GET /v1/altcha`. Challenges
  expire, work once (an in-memory replay set bounded by `max_pending`, `503
  busy` when full) and are signed with `NLH_ALTCHA_HMAC_KEY` (random per
  process without it). Configured by `[altcha]`: `enabled`, `max_number`,
  `expires_secs`, `max_pending`. The per-IP sign-up limit still applies, and
  `Altcha` is a CORS allowed header.
- Player names are unique case-insensitively (`409 name_taken`), enforced by a
  unique index. Migration 0005 keeps the oldest account's name and renames
  later duplicates by appending `-` and a few characters of their id.
- `GET /v1/players/{id}`: a player's public profile (`id`, `name`,
  `created_at`, `hands_played`) by account id or name; `404 player_not_found`.
- Private player notes: `GET /v1/me/notes`, `PUT` and `DELETE
  /v1/me/notes/{player}` with a text and a colour label; `[accounts]
  max_notes` and `max_note_bytes`.
- Cash games have URL-safe ids: `id` in `GET /v1/games` (`play-5-10` for a
  preset, `usdc-base-1-2-6max-40-200` for user-created tables), the new
  `GET /v1/games/{id}` (`404 game_not_found`) and `{"game": id}` in quick
  seat. Presets whose ids collide are refused at start-up.
- Hand history and replays: every finished hand, cash and tournament, is
  stored with the game commit that ended it (seats, starting stacks, hole
  cards, the ordered action log with blinds, board by street, pots and
  winners, rake, showdown). `GET /v1/hands` (filter by table, tournament or
  player, cursor paging) and `GET /v1/hands/{id}`. Hole cards are shown to
  their owner, when tabled at showdown, and to everybody after `[history]
  reveal_after_secs` (a tournament's hands: after the tournament ended);
  `reveal_hole_cards = false` keeps folded cards private. Table and
  tournament-table views carry `last_hand`. The engine now keeps an action
  log, and never stores the undealt deck.

- Web: clean, indexable URLs with the History API (`/cash/play-5-10`,
  `/tournament/<id>`, `/table/<id>`, `/hand/<id>`, `/player/<id>`, …) instead
  of `#/` routes, per-route titles, descriptions and canonical links, a 404
  screen and `robots.txt`. Static hosts must fall back to `index.html` (Caddy:
  `try_files {path} /index.html`).
- Web: a hand replay screen (`/hand/<id>`) for recording and sharing: step,
  play at 1×/2×/4×, scrub, keyboard control, a synced action log, winners and
  the reveal state; "Last hand" on every table, hand lists for tables,
  tournaments, players and "My hands".
- Web: player pages, and private notes with a colour label from any seat
  name; noted players carry a coloured dot.
- Web: the Altcha proof is solved in a Web Worker while the sign-up form is
  open.
- A zero-dependency Node reference runtime for AI agents
  (WebSocket push as the trigger, an OpenAI-compatible model or rules as the
  policy, a safe fallback before the shot clock, notes per opponent), and the
  [AI agents](https://nlh-rs.github.io/NLH/guide/ai-agents) guide.

### Changed

- `POST /v1/tables/seat` accepts `game` (a game id) as the way to name a game;
  `preset` and `asset` keep working. A full user-created game answers `409
  table_full`.
- The end-to-end simulator and the integration tests solve the new proof of
  work themselves.

- Web: light-theme primary buttons use light text on a deeper brass (AA
  contrast); buttons share one set of heights, a refined fill, a focus ring
  and pressed and disabled states.
- Web: compact lobby tools on short screens (search and a Filters toggle on
  one row), glass empty states, and a withdraw token picker that is a real
  combobox (search, keyboard, balances and networks per token).
- Web: the Profile shortcut in the top corner is gone on phones, where the
  dock already has it.

### Fixed

- A table nobody was playing at kept showing its last hand for ever: a
  face-up river board, or a winner who had left. A finished hand now stays in
  the table view for `games.hand_delay_ms` only; if no hand follows, the
  driver clears it with a new revision (so polls and pushes update), and a
  table restored after a restart shows none. Tournament tables always deal
  again or are dissolved while the tournament runs.
- Web: after creating an account every screen stayed a skeleton until a
  reload; a new account is now pending until its key is acknowledged, and
  signing in with a pasted key no longer cuts it to 32 characters.
- Web: a cash game's details are no longer cut off on phones, and the
  cashier's last block clears the bottom dock.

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

[0.11.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.11.0
[0.10.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.10.0
[0.9.3]: https://github.com/NLH-rs/NLH/releases/tag/v0.9.3
[0.9.2]: https://github.com/NLH-rs/NLH/releases/tag/v0.9.2
[0.9.1]: https://github.com/NLH-rs/NLH/releases/tag/v0.9.1
[0.9.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.9.0
[0.8.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.8.0
[0.7.1]: https://github.com/NLH-rs/NLH/releases/tag/v0.7.1
[0.7.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.7.0
[0.6.5]: https://github.com/NLH-rs/NLH/releases/tag/v0.6.5
[0.6.4]: https://github.com/NLH-rs/NLH/releases/tag/v0.6.4
[0.6.3]: https://github.com/NLH-rs/NLH/releases/tag/v0.6.3
[0.6.2]: https://github.com/NLH-rs/NLH/releases/tag/v0.6.2
[0.6.1]: https://github.com/NLH-rs/NLH/releases/tag/v0.6.1
[0.6.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.6.0
[0.5.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.5.0
[0.4.2]: https://github.com/NLH-rs/NLH/releases/tag/v0.4.2
[0.4.1]: https://github.com/NLH-rs/NLH/releases/tag/v0.4.1
[0.4.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.4.0
[0.3.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.3.0
[0.2.0]: https://github.com/NLH-rs/NLH/releases/tag/v0.2.0

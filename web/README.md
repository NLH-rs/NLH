# nlh web front end

A static, dependency-free browser client for the `nlh` server: a poker room
with a cash-game lobby, tournaments, live tables, a multi-chain wallet and
account handling. Plain ES modules, no build step, no npm, no external fonts,
scripts or images.

## Design

- **Mobile first, one screen.** The app shell never scrolls as a page; lists
  scroll inside their panel. The table screen always fits the viewport: a top
  bar, the stage and a fixed-height action dock, from a 320 px phone to 4K and
  on phones held sideways.
- **Seats never overlap.** Seats sit on the rail of a stadium-shaped table at
  equal arc lengths, sized from the perimeter available for the seat count;
  the hero is always at the bottom. The board is placed in a band no seat
  reaches into. Cash tables keep a place for every seat (tap an empty one to
  sit); tournament tables spread the remaining players evenly.
- **Built for scale.** The lobby lists cash *games* (`GET /v1/games`: tables
  grouped by stakes) and seats players with quick-seat instead of listing
  thousands of tables. Networks are filter chips; tokens, tables and
  withdrawal assets are chosen in searchable sheets backed by a virtual list,
  so 1,000 tokens or 10,000 rows render only the visible rows. There is no
  `<select>` anywhere.
- **Themes.** Dark and light (system default, switch in the header or the
  account page), and an optional four-colour deck. `theme-init.js` applies the
  saved choice before the first paint. The page background is a casino carpet
  drawn with CSS gradients; the felt carries the brand in its centre.
- **State.** Updates arrive over WebSocket and fall back to polling. Cash
  table pushes older than the state on screen are dropped, so an action's
  response is never overwritten by a late push; joining, rebuying and acting
  update the screen at once without a reload. Tournament players follow the
  game: to their table when it starts, to a new table when rebalanced, and
  back to the results when knocked out.

## Layout

| Path | Purpose |
|---|---|
| `index.html`, `style.css`, `favicon.svg`, `theme-init.js` | Shell, design system and themes, logo, pre-paint theme |
| `config.js` | API origin |
| `app.js` | Hash router, top bar, bottom tab bar, session wiring |
| `js/api.js`, `js/session.js` | HTTP client and server clock, token storage |
| `js/live.js` | WebSocket client: ticket auth, backoff, resubscribe, polling fallback |
| `js/store.js`, `js/format.js`, `js/prefs.js` | Shared state; exact BigInt money formatting; display preferences |
| `js/ui.js` | Icons, avatars, chips, segmented tabs, sheets, virtual list, pickers, amount sheet |
| `js/pages/*.js` | Lobby (cash and tournaments), table, tournament, wallet, account |

Routes are hash based (`#/lobby`, `#/tournaments`, `#/wallet`, `#/account`,
`#/table/<id>`, `#/tournament/<id>`, `#/tournament/<id>/table/<n>`), so any
static file server works without rewrite rules.

## Deploy

Copy the directory to the web root of `https://nlhe.top`. Caddy example:

```caddy
nlhe.top {
	root * /srv/nlhe
	file_server
	header {
		Content-Security-Policy "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self' https://api.nlhe.top wss://api.nlhe.top; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
		X-Content-Type-Options nosniff
		Referrer-Policy no-referrer
	}
}
```

The code needs nothing the policy forbids: no inline scripts or styles, no
`eval` and no `style` attributes. Positions are set through the CSSOM
(`element.style`), which a CSP does not restrict. Serve `.js` as
`text/javascript`.

The API server must allow the site origin: set
`server.cors_origins = ["https://nlhe.top"]` in `nlh.toml`. The WebSocket
upgrade is not subject to CORS but is subject to the CSP `connect-src`.

## Configure

`config.js` exports `API_ORIGIN`, `https://api.nlhe.top` by default. To use
another server, open the site once with `?api=`:

```
http://127.0.0.1:18081/?api=http://127.0.0.1:18080
```

The origin is stored in `localStorage` (`nlh.api`). `?api=` with an empty value
removes it. For a local server also allow your origin in `server.cors_origins`
and extend `connect-src` if you test under the strict CSP.

The turn countdown runs from the table's `turn_started_at` to its
`turn_deadline`, both on the server's clock; the client corrects its own clock
with the `Date` header of API responses (the server exposes it to CORS).

## Behaviour notes

- The token is kept in `localStorage` (`nlh.session`) and sent as a bearer
  header only. It is shown once at sign-up and after rotation, never logged and
  never put in a URL; WebSockets authenticate with a single-use ticket from
  `POST /v1/ws/ticket`.
- Updates arrive over WebSocket topics `lobby`, `account`, `table:<id>`,
  `tournament:<id>` and `tournament:<id>:table:<n>`. If the socket is down,
  subscribed topics are polled every 3 s while reconnecting with backoff
  (1 s to 30 s, jittered); the dot in the top bar is green when live.
- Chip amounts are integers. Token amounts are `chips * unit / 10^decimals`
  computed exactly with `BigInt`. Chip values above 2^53 would lose precision
  in the JSON parser; real balances are far below that.
- Transaction links: Base (8453) to basescan.org, Arbitrum One (42161) to
  arbiscan.io; other chains show the hash without a link. Edit `EXPLORERS` in
  `js/format.js` to add chains.

## Local testing

```sh
nlh --config nlh.toml                      # play-only config, cors_origins includes the site
python3 -m http.server 18081 --bind 127.0.0.1 --directory web
```

Then open `http://127.0.0.1:18081/?api=http://127.0.0.1:18080`.

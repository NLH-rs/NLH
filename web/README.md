# nlh web front end

A static, dependency-free browser client for the `nlh` server: account and
token handling, wallet (deposit, withdraw, payout settings), cash lobby with
quick-seat, tournaments and the live table view. Plain ES modules, no build
step, no npm, no external fonts, scripts or images.

## Layout

| Path | Purpose |
|---|---|
| `index.html`, `style.css`, `favicon.svg` | Shell, theme (dark, mobile first), logo |
| `config.js` | API origin |
| `app.js` | Hash router, header, session wiring |
| `js/api.js`, `js/session.js` | HTTP client, token and account storage |
| `js/live.js` | WebSocket client: ticket auth, backoff, resubscribe, polling fallback |
| `js/store.js`, `js/format.js` | Shared state; exact BigInt money formatting, explorer links |
| `js/pages/*.js` | Lobby, table (cash and tournament), tournament, wallet, account |

Routes are hash based (`#/lobby`, `#/wallet`, `#/account`, `#/table/<id>`,
`#/tournament/<id>`, `#/tournament/<id>/table/<n>`), so any static file server
works without rewrite rules.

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
`eval`, and no `style` attributes (layout state is expressed with classes and
`<progress>`). Serve `.js` as `text/javascript`.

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
  (1 s to 30 s, jittered); the header badge shows Live, Connecting or Polling.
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

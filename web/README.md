# nlh web client

The browser poker room for the `nlh` server: a cash-game lobby,
tournaments, live tables, a multi-chain cashier and a profile. Plain ES
modules and CSS, no build step, no npm, no external fonts, scripts or images.

## Design

- **Mobile first, one screen.** The page never scrolls. The table owns the
  whole viewport (bar, felt, action dock) from a 320 px phone to 4K and on
  phones held sideways, where the dock moves to a column on the right. Other
  screens scroll inside their own panel, and their last block always clears
  the dock.
- **One rhythm.** Every page is one full-width column (`--page-w`) with one
  panel padding and gap (`--pad`, `--gap`) and three control heights
  (`--h-sm` 36, `--h` 44, `--h-lg` 52), so buttons side by side match. Inputs
  use 16 px text so phones do not zoom on focus. Text is set in the system UI
  face, whose balanced metrics centre labels in buttons and pills. An empty
  list fills its panel and centres its message.
- **Skeletons, not spinners.** The first paint is the shape of the screen
  being opened (lobby tiles, a page, the felt), and each screen shows
  placeholders shaped like its content (tiles, the tournament hero, balance
  rows, the deposit QR, the withdrawal form, the felt and board) until data
  arrives.
- **No header, no modals.** Navigation is a floating dock at the bottom of
  phones and a slim rail on wide screens; it hides at the table. A game opens
  in place (a side pane on desktop, the whole panel on phones). Sign-up,
  buy-in, top-up, leaving and confirmations happen inline, in the panel or in
  the table's action dock, never in a dialog.
- **Seats never overlap.** The felt is a superellipse fitted to the stage;
  seats sit on its rail at equal arc length with the player at the bottom,
  clockwise in the order of play. Seat boxes shrink until no two overlap, the
  board is sized into the band between the seats, and bets are kept off the
  board (`js/poker/geometry.js`). Tests check 2 to 9 seats from 320×300 up.
  Playing cards are `.pcard`; `.card` is the page panel.
- **Built for scale.** The lobby lists cash *games* (`GET /v1/games`: tables
  grouped by asset, stakes and size) and seats players with quick seat, so
  10,000 tables cost one tile per game. Networks are filter chips; tokens are
  found with search, and long lists (balances, players) are virtual, so
  1,000 tokens render only the rows in view. There is no `<select>`.
- **Casino look.** An art-deco brass-on-midnight floor (ivory in the light
  theme) drawn with CSS gradients, glass panels, a wooden rail, four felt
  colours, the room's mark on the felt and on the card backs, two- or
  four-colour decks, and amounts in chips, tokens or big blinds.
- **A dock that never jumps.** The action dock has one height in every
  state (watching, buying in, waiting, pre-actions, your turn, top-up): a
  status line and one row of controls, so the felt never resizes when the
  player's situation changes. Bet sizing, the buy-in amount, top-ups and
  sign-up open in a tray that slides up over the felt; on wide screens and
  phones held sideways, sizing sits inline in the dock. Keyboard focus goes
  to Check/Call, never to Fold.
- **Seats as one piece.** A seat's plate is one pill: avatar inside its left
  end, name and stack beside it, the turn timer along its bottom edge. Narrow
  seats (a container query) drop the avatar for the text. The hero's hand
  strength sits above their cards.
- **The room's brand on the felt.** The centre of the felt shows the room's
  mark, name and site (and "Powered by NLH" for a renamed room), scaled to
  the free space between the seats, so every screenshot advertises the room
  and nothing crosses the rail on short screens.
- **Your room, your look.** The server's `[room]` section (`GET /v1/room`)
  sets the name, tagline, description, logo, links, theme colours for both
  themes, fonts, default theme and felt (including the room's own felt) and
  an optional same-origin stylesheet. The client caches it, so returning
  visitors paint with it at once (`theme-init.js` reads the defaults).
- **Play comfort.** Bet presets (min, ½ pot, ¾ pot, pot, all-in) with a
  slider and an exact field; pre-actions (check/fold, check, call, call any);
  a shot clock ring and dock bar; turn chime and vibration; keyboard
  shortcuts F, C, R; the hero's hand strength; showdown hands; winners on the
  felt; a switcher that flashes when it is your turn at another table.

## State

Every view (WebSocket push, polling fallback, command response) goes through
a *feed* per topic (`js/core/store.js`). Game views carry a `revision` that
only grows; a feed never goes back to an older revision, so a late push can
never overwrite the response of a join or an action and the buttons always
match the server without a reload. Views are rendered per viewer, so the
socket is replaced and every feed reset when the account changes. A new
account's key is shown before the app switches to it. Tournament players are
taken to their table when the tournament starts, follow table moves, and see
their result when they are knocked out. `GET /v1/me` lists the tables and
tournaments you are in, so the lobby shows "Playing now" and the table shows
your other tables.

## Layout

| Path | Purpose |
|---|---|
| `index.html`, `theme-init.js`, `favicon.svg`, `config.js` | Shell, pre-paint theme, logo, API origin |
| `app.js` | Start-up, screen mounting, network bar |
| `css/tokens.css` | Design tokens: themes, felts, decks |
| `css/base.css`, `css/shell.css` | Controls, floor, dock |
| `css/lobby.css`, `css/table.css`, `css/pages.css` | Screens |
| `js/core/` | `room` (the room's name, logo and look from `GET /v1/room`), `api` (HTTP, server clock), `live` (WebSocket, backoff, polling), `store` (feeds, assets, account), `session`, `router`, `prefs`, `format` (exact BigInt money), `dom` |
| `js/poker/` | `cards`, `geometry` (seat layout), `handrank` (hand names) |
| `js/ui/` | `components` (chips, tabs, virtual list, combobox, amount control, toasts), `dock`, `join`, `icons`, `brand`, `qr` (QR encoder), `feedback` (sound, vibration) |
| `js/screens/` | `lobby`, `table`, `tournament`, `cashier`, `profile` |

Routes are hash based (`#/cash`, `#/cash/<game>`, `#/tournaments`,
`#/tournament/<id>`, `#/tournament/<id>/table/<n>`, `#/table/<id>`,
`#/cashier/<tab>`, `#/profile`), so any static file server works.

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

A room's `logo` and `stylesheet` are paths on this site (or a `data:` image),
so the same policy covers them; put the files next to `index.html`.

The code needs nothing the policy forbids: no inline scripts or styles, no
`eval`, no `innerHTML` and no `style` attributes; geometry is set through
the CSSOM (`element.style.setProperty`), which a CSP does not restrict.
Serve `.js` as `text/javascript`. The API must allow the site origin:
`server.cors_origins = ["https://nlhe.top"]`.

## Configure

`config.js` exports `API_ORIGIN`, `https://api.nlhe.top` by default. Open the
site once with `?api=http://127.0.0.1:18080` to use another server (kept in
`localStorage` as `nlh.api`; `?api=` with an empty value resets it).

## Behaviour notes

- The account key is kept in `localStorage` (`nlh.session`) and sent only as a
  bearer header; WebSockets authenticate with a single-use ticket.
- If the socket is down, followed topics are polled every 2.5 s while it
  reconnects with jittered backoff; a bar appears only when push is degraded.
- Token amounts are `chips * unit / 10^decimals`, computed exactly with
  `BigInt`; typed token amounts must be a whole number of chips.
- Explorer links: Ethereum, OP, BNB, Polygon, zkSync, Base, Arbitrum,
  Avalanche, Linea, Scroll and Sepolia (`EXPLORERS` in `js/core/format.js`).
- The turn clock runs on the server's clock, corrected from the `Date` header.

## Local testing

```sh
nlh --config nlh.toml                      # cors_origins includes http://127.0.0.1:18081
python3 -m http.server 18081 --bind 127.0.0.1 --directory web
```

Then open `http://127.0.0.1:18081/?api=http://127.0.0.1:18080`.

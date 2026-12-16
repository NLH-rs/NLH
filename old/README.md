# NLH classic client

For the default website and native apps, see [web/](../web/README.md).
This is an independent archive. The default client does not read these files.

The browser poker room for the `nlh` server: a cash-game lobby,
tournaments, live tables, a multi-chain cashier and a profile. Plain ES
modules and CSS, no build step, no npm, no external fonts, scripts or images.

## Money mode and invitations

Profile → Play money switches both lobbies and the balance list. This is
a per-account, per-device setting, initially `[room] play_money_default`
(false). A direct game URL still opens that game. Existing seats and balances
are unaffected by switching. Game deposits open a dialog over the active screen.

Profile invitations and game links use a public player number, never a key.
The guest can remove it before signing up. For native clients set `server.web_url`
so shared links open the website. See [native setup](../src-tauri/NATIVE.md).

## Design

- **Mobile first, one screen.** The document never scrolls. The table owns the
  whole viewport (felt and action island) from a 320 px phone to 4K and on
  phones held sideways, where the island moves to a column on the right.
  There is no title bar: the back and menu buttons float in the felt's top
  corners (the layout keeps seats out from under them), and the table's
  stakes, size, network and name are printed on the felt under the room's
  brand. Voice and video, the player's other tables (with a badge on the
  menu button when it is their turn there) and the settings are in the menu.
  Pages (Cashier, Profile, a tournament, a player) scroll as one across the
  entire screen area, including their side gutters; no page holds a scroll
  area of its own, and long lists (balances, tournament players) follow the
  page's scroll (`VirtualList` with `page: true`). The lobby is the one
  panel with a fixed toolbar, whose list is the only scroller on it. The
  bottom navigation floats over the content on phones: a scroll area runs beneath it and pads its end by the dock's height, so the last row clears it. The desktop rail
  compacts and scrolls in short windows.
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
- **Navigation stays out of the way.** Navigation is a floating dock at the bottom of
  phones and a slim rail on wide screens, and it is the only place for the
  sections (cash, tournaments, cashier, profile): the lobby has no tabs and no
  profile capsule of its own. It hides at the table. A game opens
  in place (a side pane on desktop, the whole panel on phones). Sign-up,
  buy-in, top-up, leaving and confirmations happen inline, in the panel or in
  the table's action dock, never in a dialog.
- **Motion that means something.** Hole cards fly from the dealer button to
  each seat in deal order (yours turn face up as they land), the flop is
  dealt card by card and the turn and river one card, each turning over.
  Bets sweep into the pot at the end of a street, and a finished hand is a
  showdown (below): hands turn over, the winning five light up, the pots slide
  to their winners. The stage patches the felt instead of rebuilding it: unchanged
  seats, chips and board cards keep their nodes, so nothing already on the
  table flashes when a card is added (`js/ui/stage.js`, `js/ui/motion.js`,
  Web Animations on transform and opacity only). Reduced motion gets fades.
- **Hidden means gone.** `[hidden]` always wins over a component's
  `display`, so an invisible layer (the camera spotlight) never catches taps,
  and the action dock and its trays sit above everything on the felt.
- **Stable table layout.** The felt is a superellipse fitted to the stage.
  seats sit on its rail at equal arc length with the player at the bottom,
  clockwise in the order of play. Seat boxes shrink until no two overlap, the
  board is sized into the band between the seats, and bets are kept off the
  board (`js/poker/geometry.js`). The bottom seat reserves space for the
  player's cards even before they sit. The felt and board stay in place when
  the player joins. Playing cards are `.pcard` and page panels are `.card`.
- **Built for scale.** The lobby lists cash *games* (`GET /v1/games`: tables
  grouped by asset, stakes and size) and seats players with quick seat, so
  10,000 tables cost one tile per game. Networks are filter chips; tokens are
  found with search, and long lists (balances, players) are virtual, so
  1,000 tokens render only the rows in view. There is no `<select>`. The
  withdrawal token picker is an ARIA combobox over a virtual listbox: each
  option shows the token, a network chip and the balance, arrows, Home/End,
  Enter and Escape work, an outside tap closes it, and it is sized to the room
  above the dock (opening upwards when there is more room there). The lobby's
  toolbar is one compact strip on every screen: search (an icon until wanted),
  table size (or tournament status) as icons, a grid or list switch, and the network strip
  with logos, so a phone spends two lines on filters and a wide screen one.
- **Casino look.** An art-deco floor (ivory in the light theme) drawn with
  CSS gradients in the accent colour, glass panels (empty states are glass
  too), a wooden rail (lit from above, with grain, a rim and a bevel), four
  felt colours with a velvet nap, the room's mark on the felt and on the card
  backs, two- or four-colour decks, and amounts in chips, tokens or big blinds.
- **An island that never jumps.** The action island floats clear of the
  screen's edges and has one height in every state (watching, buying in,
  waiting, pre-actions, your turn, top-up): a status line and one row of
  controls, so the felt never resizes when the player's situation changes.
  Amount buttons are split: the main half plays the amount it shows (the
  minimum raise, the usual buy-in, the full top-up) in one tap, and the caret
  beside it opens a tray over the felt to choose another. On narrow phones
  secondary actions (lobby, leave, top up, cancel) are icon buttons. On wide
  screens and phones held sideways, sizing sits inline. Trays, the menu and
  the side pane are as tall as their content and only scroll when the screen
  is shorter than that. Keyboard focus goes to Check/Call, never to Fold.
- **Seats as one piece.** A seat's plate is one pill: avatar inside its left
  end, name and stack beside it, the turn timer along its bottom edge. The
  stack is never truncated: the name ellipsizes, and the stack's font size is
  computed in CSS from the room left and the characters to show (`--vc`,
  `--uc` set by `js/ui/seat.js`, `cqw` units), down to 8 px. Amounts use
  `money(..., { compact: true })`: exact below 10,000 ("1,965"), then three
  significant digits ("12.4K", "1.25M"); tokens are truncated to about three
  significant digits ("0.000196 ETH") and big blinds stay short ("98.3 BB",
  "50K BB"); the exact value is the seat's `aria-label` and the stack's
  `title`. Narrow seats (a container query, 100 px and under) drop the avatar
  and the unit for the text. The hero's hand strength sits above their cards.
- **Cameras stay in their box.** A camera never grows past the seat box that
  `layoutTable` keeps clear of every other seat, the board and the bets, so
  turning one on or off moves nothing else on the felt. Another player's
  tile fills their box above the plate (about 4:3, replacing the avatar);
  the hero's is a round tile 1.25 plate heights wide at the plate's left end,
  rising over its top edge, and the plate's text yields the room. Both fade
  in (not with reduced motion).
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
  felt; a menu badge that flashes when it is your turn at another table.
- **Replays.** Every finished hand has a page, `/hand/<id>`: the table's own
  felt plays the hand back one event at a time (the deal, each blind and
  action, each street, the result) with play/pause, first/previous/next/last,
  1x/2x/4x, a scrubber, the keyboard (arrows, space, Home, End) and an action
  log that follows the step. Seats show their stacks at the deal, the button,
  bets and the pot at every step, and at the end the same showdown as at the
  table (the result step plays it from its start). It is built for screen recordings: nothing but the felt, a caption and
  the controls, in portrait and wide. A link button copies (or shares) the
  address. See "Replays and who sees which cards".
- **Players and private notes.** Tap a seat's plate, at a table or in a
  replay, and an inline pane (no modal) shows the player with a link to
  `/player/<id>` in a new tab and your private note: free text and a colour. Noted players
  carry a small dot of that colour on their seats everywhere. Hover or
  keyboard-focus the plate to preview your note and colour; on touch, tap
  the plate to open the player pane. The player page
  shows the member-since date, hands played and recent hands. Notes live on
  the server (`PUT`/`DELETE /v1/me/notes/{player}`) and are read once per sign-in.
- **Hand history lists.** Open *Hand history* from a table menu or *Hands*
  from a tournament. On Profile, *My hands* opens a dialog and requests only
  one page of 20 hands at a time. Use *Newer*, *Older*, or *Newest* to browse
  the history, and select a hand to open its replay.
- **Voice and video at the table.** Seated players find three toggles in the
  table menu: join/leave, microphone, camera (where the room's `[voice]`
  allows it; `GET /v1/room` says so); the microphone and camera join the
  chat by themselves. Spectators read a hint to take a seat. A dot on the
  menu button shows the chat is on, the menu counts the others in it, and a player alone
  in it is told that the others must join to hear them. Audio the browser
  refuses to autoplay starts on the next tap. Nothing asks for a device until the player
  turns it on, and turning it off releases it (the camera light goes out).
  A camera replaces the small avatar with a big tile that fills the seat,
  with the hole cards on top; your own preview is in your plate. The plate of
  whoever is speaking lights up and the microphone state is a glyph on it,
  measured locally from the audio (no server round trip). Media goes through
  the server's SFU (`js/rtc/voice.js`); a tournament move takes the chat to
  the new table. See the server's docs/guide/voice.md.
- **AI agents.** Profile has one compact block: a prompt in a copyable box
  and a Copy button. The prompt already holds a working agent key, the link
  to `/skill.md` and the MCP URL for agents that cannot run commands. Every
  account has a default key that the server derives from the account key, so
  it is always shown again with nothing to generate (revoking it is final).
  Managing keys (list, revoke, create more; a new key is shown once), MCP
  setups (Claude, opencode, Codex, Cursor), the skill and the reference
  runtime sit in collapsed sections below.
  Seats played with an agent key carry an *AI* badge for everyone, while the
  owner watches the same account, hole cards included.
- **Proof of work, not a CAPTCHA.** Creating an account (and opening a table or
  tournament) needs a solved Altcha challenge. It is solved in a Web Worker
  while the visitor types, so submitting rarely waits. See "Altcha".

## UI foundation

The pieces every screen is built from. Use them, do not restyle around them.

**Icons** (`js/ui/icons.js`). Line icons on a 24-unit grid, `currentColor`,
stroke 1.8, round caps and joins, sized by CSS (`svg.icon`, 20 px, 18 px in a
button). `icon(name, label?)` is decorative unless given a label; `hasIcon(name)`.
A new icon is a list of path strings (stroked) or `{ d, fill: true }` shapes
(solid dots), drawn with 2 units of padding. Names: money (`cash`, `cashier`,
`deposit`, `withdraw`, `hash`, `chip`, `history`, `trophy`), people (`profile`,
`users`, `user_plus`, `login`, `logout`, `key`, `agent`), table actions (`fold`,
`raise`, `check`, `bolt`, `seat`, `leave`, `topup`), editing (`edit`, `trash`,
`note`, `copy`, `refresh`, `send`, `link`, `external`, `share`, `lock`),
navigation (`back`, `arrow_left`, `arrow_right`, `chevron`, `chevron_up`,
`down`, `close`, `plus`, `minus`, `more`, `search`, `filter`), status (`info`,
`help`, `warning`, `clock`, `wifi_off`, `spark`), look (`palette`, `sun`,
`moon`, `monitor`, `sound`, `mute`, `vibrate`) and the table sizes `size_any`,
`size_hu`, `size_36`, `size_full`. `tableIcon(seats, kind)` draws a table seen
from above with 2 to 9 seat dots (`kind`: `outline`, `soft`, `felt`).
`js/ui/chains.js` is the separate multi-colour set of network logos (the solid,
brand-coloured disc): `chainLogo(chainId | null | 'all', { className, label })`
for Ethereum (1), Base (8453), Polygon (137), Arbitrum One (42161) and BNB Smart
Chain (56), `null` for play money, `'all'` for all networks, a neutral generic
logo for any other id; `assetChainLogo(asset)`, `chainName(id)`,
`chainOfNetwork(assets, name)`. They are the badge on token marks (`.tm-chain`)
and appear in filter chips (`chips` items take `chain`) and network chips.

**Buttons** (`js/ui/button.js`). One component:
`button({ label, icon, detail, variant, size, iconOnly, collapse, block, href, ...attrs })`.
Variants `primary` (the screen's main action), `secondary` (default), `ghost`
(toolbars and navigation) and `danger`; sizes `sm`, `md`, `lg` are `--h-sm`
(36), `--h` (44) and `--h-lg` (52). Every button has an icon and a label;
`iconOnly` gives a square with an `aria-label` and a tooltip (`iconButton`).
On narrow, mobile-like screens (up to 599 px wide, or a phone held sideways)
every variant but `primary` collapses to its icon (the label stays for screen
readers and as a tooltip); a primary action whose meaning is its words (Fold,
Call 50, Buy in, Register, Withdraw) keeps its text. Override with
`collapse: true | false`. `detail` is a value shown with the label (under it on
narrow screens, after it on wide ones). `setButton(el, { icon, label, detail })`
repaints one; `confirmButton` and `copyButton` (in `components.js`) take the
same options. States: hover, pressed, `:focus-visible`, disabled, `.is-busy`,
`.armed`. CSS: `.btn`, `.btn-primary|secondary|ghost|danger`,
`.btn-sm|md|lg`, `.btn-icon`, `.btn-collapse`, `.btn-block`.

**Accent colour.** `--accent-src` is the one input. `css/tokens.css` derives
`--accent` (clamped into a lightness band that reads on the theme),
`--accent-hi`, `--accent-lo`, `--accent-text`, the `--fill*` surface shades,
`--line*`, `--sel-bg`, `--ring` and the floor's pattern from it with
`oklch(from ...)` and `color-mix()`, and `--on-accent` (near-black or
near-white, whichever contrasts with `--fill`). Browsers without relative
colours use plain mixes. The room's `[room.theme]` accent sets `--accent-src`
per theme; a visitor's pick (Profile, Look and feel: the room's accent, seven
presets, any colour) replaces it. It is stored as `nlh.accent`
(`prefs.accent`, `setPref('accent', '#rrggbb' | null)`) and applied by
`theme-init.js` before the first paint. Never write a literal brass colour.

**Info tips** (`js/ui/tooltip.js`). `infoTip({ text, label })` is a small (i)
button that replaces a sentence of explanation; `tip(el, text)` or `data-tip`
puts a tooltip on any element (icon-only buttons have one). One shared bubble
in the top layer: it shows on hover, keyboard focus and tap (an info button
toggles on tap), Escape closes it, it is placed with fixed coordinates inside
the viewport and takes no room, so it never shifts the layout. An info button
is described to screen readers with `aria-describedby`.

**Messages never move the layout.** A message about a field or a form goes in
a message slot: `messageSlot({ hint })` (or `field({ label, control, info })`,
which wires one up) is a line of fixed height (`--msg-h`) under the control
that swaps between its hint and a problem (`msg.error(text)`, `msg.ok(text)`,
`msg.clear()`), with a live region for screen readers and the full text as a
tooltip if the line cuts it. Anything that belongs to no field (saved, a
network error) is a `toast`, which floats over the page. Never insert or remove
a line of text in a form. Keep messages to one short line (`errorText` maps the
server's codes), and put explanations in info tips.

**Scrolling.** A page never nests a scroll area in its scroll: it scrolls as one and
a long list follows it. A container scrolls only when it holds more than it has room
for. Its room is exact: the table's tray measures from its container (`100cqh`
of `.table-screen`) minus the island, and frames (the tray, menu and panes) are
a ring (`box-shadow`), not a border, so a frame never makes content one pixel
too tall. Only the tray's body scrolls, never its header. Scrollbars are thin
and themed (`scrollbar-width`, `scrollbar-color` on `:root`).
`overscroll-behavior: contain` is only for overlays over a page that does not
scroll. The cause of the bet tray's scrollbar in a short window was that its
`max-height` was `100dvh` less four hand-counted offsets while its border added 2
px, so a tray that needed 1 to 2 px more than its room (and showed no problem
at any other height) got a full-height scrollbar, which in turn took width
from its controls.

**Standard blocks** (`js/ui/components.js`, additive). `chips({ className })`:
`chips-seg` makes a strip one track, `chips-compact` shows only the logo or icon
of every chip but the chosen one below 1100 px, `chips-icons` only the logo or
icon of all, always; every chip's label is its tooltip when hidden. A switch is
a button with `aria-pressed`. `phasePill(phase)` is a tournament's status with
its icon, `cardTitle(icon, title, info?)` the heading of a card with an info tip
in place of a sentence, `expandableSearch` the search every toolbar uses.
`VirtualList({ page: true })` has no scrollbar: it is as tall as its rows and
paints only those in view of the page (`.screen`). `joinPanel` keeps its
explanation behind an info icon. The figure (`.stat`), the lobby tile (`.tile`,
`--tile-h`) and the game pane (`.detail`) are one size each, whatever they hold.
The lobby's game pane (`.lobby-pane`, and its skeleton) has one box whichever game is
selected (measured 380x600 at 1280x800 for four games); tournament tiles share the
cash tile's height and `tableIcon`. A tournament page has no scroll area of its own
(`.tourney-body` is `overflow: visible`), so the wheel over it scrolls the page.
A transaction link is `explorerTxUrl(assets, chainId, hash)` from the asset's
`explorer_url`, absent when null.

**Right to left.** Use logical properties (`inset-inline-start`,
`margin-inline-end`, `border-start-end-radius`, `text-align: start`) and
`--dir` (1, or -1 under `dir="rtl"`) for a translation. Text is never CSS
`content`, and no sentence is assembled from fragments: strings live in JS, whole.

## Languages

The client speaks 13 languages: English (`en`), Tiếng Việt (`vi`), Português
(Brasil) (`pt-BR`), Bahasa Indonesia (`id`), 简体中文 (`zh-CN`), فارسی (`fa`),
हिन्दी (`hi`), اردو (`ur`), Українська (`uk`), Русский (`ru`), Español (`es`),
Tagalog (`tl`) and বাংলা (`bn`). Persian and Urdu are right to left. A visitor
picks one in Profile > Look and feel (`js/ui/language.js`, one radio chip per
language, each named in its own language); until they do, the first of the
browser's languages we speak is used, else English. The choice is kept in
`localStorage` (`nlh.lang`). There is no build step: the messages are plain ES
modules, loaded on demand.

### How it loads

- `js/core/i18n.js` is the whole API (below). It awaits its language file at
  the top level, so every module that imports it starts with the right
  language: nothing paints in English first. `theme-init.js` (the classic
  script that also applies the theme) reads the saved code before the first
  paint, sets `<html lang dir>` and starts the download with a
  `modulepreload` link, so Persian and Urdu never flash left to right.
- `locales/<code>.js` is `export default { 'key': 'text', ... }`: one key per
  line, `//` comments on their own lines. A file may also nest objects
  (`{ lobby: { title: '...' } }`); keys are the dotted paths. English
  (`locales/en.js`) is always loaded and is the fallback for a key a language
  lacks (or a plural form it lacks), so a half-translated language still works.
- A language switch (`setLocale`) loads the file, updates `<html lang dir>`,
  saves the choice and fires `localeChanged`. `app.js` answers it by rebuilding
  the shell (skip link, navigation name, dock, document title) and remounting
  the current screen, keeping its scroll position and the focus of any
  control marked `data-focus-key`. So a screen needs no language code of its
  own: it builds its text with `t()` when it mounts. A screen that keeps text
  it built earlier (a list it does not rebuild on update) can subscribe to
  `localeChanged` instead.
- Dates, relative times, lists and numbers come from `Intl` with the active
  language (`js/core/format.js`); numerals are Latin in every language
  (`NUMBERING` in `i18n.js`: amounts, stakes and the digits people type
  stay in one script), grouping and decimal marks follow the language, and a
  language's own calendar is kept (Persian dates are Solar Hijri).
  `chipsFromToken` reads a comma as the decimal mark too.

### The API (`js/core/i18n.js`)

| | |
|---|---|
| `t(key, params?)` | The message, `{name}` placeholders filled from `params`. Numbers are formatted for the language (`{count}` in `3,000`). An unknown key logs `[i18n] missing key: x` once and returns the key. |
| `t('x.items', { count })` | Plural: `count` picks the form by the language's CLDR rules (`Intl.PluralRules`). Messages are `'x.items.one'`, `'x.items.other'` and, where the language has them, `.zero .two .few .many`. `.other` is the fallback. |
| `tRich(key, params)` | Like `t`, for a placeholder that is a DOM node (a link, a bold name): returns an array of strings and nodes to spread into `h(tag, props, ...)`. |
| `hasMessage(key)` | Whether English has the key (for keys built from data, such as an error code). |
| `setLocale(code, { persist = true })` | Loads and switches; resolves to the active code (the previous one if the file could not be loaded). |
| `locale()`, `direction()`, `LOCALES`, `match(tag)`, `negotiate()` | The active code and writing direction; the list (`code`, endonym `name`, `dir`, `intl`); `"pt-PT"` to `pt-BR`; saved choice, then `navigator.languages`, then `en`. |
| `localeChanged` | `Emitter`; fires `(code)` after a switch. |
| `numberFormat(opts)`, `dateFormat(opts)`, `relativeFormat(opts)`, `listFormat(opts)`, `collator(opts)` | Cached `Intl` formatters for the active language. |
| `format.js` | `fmtInt`, `fmtNumber`, `fmtPercent`, `fmtCompact`, `fmtDateTime`, `fmtWhen`, `fmtTime`, `fmtMonth`, `fmtRelative`, `fmtSpan` (units, "1 hr 5 min"), `fmtList`, `compareText`, `networkName` / `networkLabel` ("Play money" is a key, the text is `network.play`), `tokenAmount` (for people) and `tokenAmountPlain` (`1234.5`, for an input). |

### Writing messages

1. **Every user-visible string is a message**: text, `aria-label`, `title`,
   `placeholder`, tooltips, toasts, page titles, empty states. Add the key to
   `locales/en.js` and use `t('area.name')`. Never concatenate fragments
   (`'You have ' + n + ' chips'`): a language orders words differently. One
   whole sentence per key, with `{placeholders}`.
2. **Key names** are `area.thing`, `area.thing.detail`: `lobby.noGames`,
   `profile.key.copy`, `tournament.startNow`, `error.<api code>`. The area is
   the screen or component (`lobby`, `cashier`, `tournament`, `profile`,
   `auth`, `join`, `agents`, `note`, `hands`, `player`, `pref`, `table`...);
   `common.*` is for words shared by several screens. Name what the text *is*
   (`cashier.enterAmount`), not how it looks (`cashier.redText`).
3. **Plurals**: any message with a number of things is a plural key.
   `t('lobby.tablesCount', { count: n })` with
   `'lobby.tablesCount.one': '{count} table'` and `.other`. English needs
   `one` and `other`; other languages add the forms they have (the sync tool
   writes them). Two counts in one sentence: pick the plural of the main one
   and put the other in as a nested message (`lobby.fact.openSeatsAt`).
4. **Tables of labels** (a list of options, a status map) hold the *key*, not
   the text, and call `t()` where they draw; a module-level `t()` would keep
   the language of the first load.
5. **Not translated**: the room's and players' names, token symbols, the
   poker notation (stakes `1/2`, `BB`, card ranks and suits, `All-in` in the
   table's own wording is a message but `100 BB` is not), the text of the
   message handed to an AI agent (it points at an English skill), commands and
   configuration snippets, and the server's own error messages (an API error
   code with an `error.<code>` message is translated, an unknown one shows the
   server's text). Give a new API error code its `error.<code>` message.
6. Keep message text free of markup. A link inside a sentence is
   `tRich('x.help', { link: h('a', { href }, t('x.helpLink')) })` with
   `'x.help': 'See {link} for details.'`.
7. Do not assume a direction (below), the length of a text (German or Russian
   run 30 to 40 % longer; Chinese is shorter) or an order of words.

### Adding or changing strings

1. Edit `locales/en.js` (keep the one-key-per-line layout, put the key in its
   section).
2. Run `node old/tools/i18n.mjs sync`: every other language file gets the new
   key as the English text marked `// TODO`, in the same order as English, with
   the plural forms its language needs. Translations already there are kept
   verbatim; keys that left English are dropped.
3. `node old/tools/i18n.mjs check` fails (exit 1) when the code uses a key
   that English lacks, a language lacks or invents a key, a `{placeholder}`
   differs from English, or `theme-init.js` disagrees with `LOCALES`. It also
   prints how many lines of each language are still `// TODO`.

Translators open `locales/<code>.js`, replace the text of each `// TODO` line
(keep the key, the `{placeholders}` and the quoting; delete the `// TODO`) and
run `check`. The files are copies of English until then, so an untranslated
language is usable.

### Adding a language

Add `{ code, name (endonym), dir, intl }` to `LOCALES` in `js/core/i18n.js`
and to the list in `theme-init.js` (1 for right to left), run
`node old/tools/i18n.mjs add <code>`, translate, and run `check`.

### Right to left (Persian, Urdu)

`<html dir>` follows the language. The CSS uses logical properties
(`margin-inline-start`, `inset-inline-end`, `padding-inline`, `text-align:
start`), so a page mirrors by itself. Rules for new CSS:

- No `left`/`right`, `margin-left`, `border-right`, `text-align: left`, four-value
  `padding`/`margin` shorthands that mean left and right, or `translateX(n)`.
  Use `inset-inline-*`, `padding-inline: a b`, `text-align: start`, and for a
  sideways translation `translate: calc(n * var(--dir)) 0` (`--dir` is 1 or -1).
  A gradient that runs with the reading direction uses `calc(90deg * var(--dir))`.
- Icons that point somewhere (`back`, `arrow_left`, `arrow_right`, `chevron`,
  `first`, `last`, `play`, `login`, `logout`, `send`) carry `.i-flip` (set by
  `icon()`) and are mirrored by `[dir="rtl"] svg.icon.i-flip`. Add a new
  directional icon to `FLIPS` in `js/ui/icons.js`.
- **The poker table does not mirror.** `.stage` (the felt, in the table and
  in a replay) is `direction: ltr` (css/base.css): seats, hole cards, the board
  (dealt left to right), bets and the dealer button keep their places in every
  language, and the seats' coordinates are physical (`left`/`top` from
  `js/poker/geometry.js`). Everything around the felt (back and menu buttons,
  the action bar, trays, panels) does mirror. Text placed on the felt (a name,
  a status line in Persian) is ordered by its own script; give it
  `unicode-bidi: plaintext` or `dir="auto"` when it is user text, and
  `ltr(...)` from `core/dom.js` for figures such as `10 / 20` or `400 - 2,000`
  (a space and a slash between numbers reverse in a right-to-left run). Code,
  keys, addresses and commands (`pre`, `code`, `.mono`) stay left to right.
- Small upper-case labels use `letter-spacing: var(--track)`: it is `0` for the
  scripts whose letters join or stack (Arabic, Devanagari, Bengali), which must
  never be tracked out.
- `css/tokens.css` ends the font stacks with faces for Arabic, Devanagari,
  Bengali and Chinese, so a system whose own fallback is weak still has one.

## The showdown

A finished hand is shown the way a card room does, from the server's data only
(no hand is evaluated in the browser: `table.hand.players[].hand|best`,
`table.hand.pots[]`, or `seats[]` and `pots[]` of `GET /v1/hands/{id}`).
`js/poker/showdown.js` turns it into a *result* (pots in order, main first;
each with its winners, their hand category and five cards) and a sequence of
phases that the table and the replay both play:

1. **Reveal.** Hands that were tabled turn face up on their seats (one seat
   after another) and every seat that showed gets a muted hand-name tag. A
   player who lost their last chips is dropped from `seats` as the hand ends:
   their seat is drawn from the roster seen earlier in the hand.
2. **One phase per pot.** The pot's winners' best five cards are lifted and
   ringed in the accent colour on the board and in their hole cards (`is-win`),
   all other cards dim (`is-dim`); the pot's chips slide from the pot to each
   winner; the winner's plate shows the hand name and the chips won so far
   (the pot pill counts down what is left in the middle). A split pot lights
   every winner's five. The last pot's phase stays until the next hand.
3. **Without a showdown** (everyone else folded) there is one phase: the chips
   slide to the winner, whose plate says "Winner" and "+amount". Nothing turns.

The badge overwrites the plate's text, never sits beside it: the seat keeps the
box `poker/geometry.js` gave it, so nothing moves at any size. On a plate
under 130 px a short hand name is used ("Trips"). Cards are marked in place
(the stage keeps their nodes), so they ease instead of flashing. There is no
text banner; the same sentences go to a polite `sr-only` live region ("Tom
wins 9 from the main pot with Two pair, Kings and Tens."). Reduced motion keeps
the ring and the dimming and drops the lift, the flights and the flips.

Pace: the server keeps a finished showdown on screen for
`games.showdown_delay_ms` (5 s) plus `showdown_pot_delay_ms` (1 s) per extra
pot, and an uncontested hand for `hand_delay_ms`; `schedule()` fits the
phases into that (0.9 s of reveal, the rest in equal shares, at least 1.4 s
per pot). A view that arrives with the hand already under way (reload,
reconnect) starts at the phase `hand_ended_at` puts it in. The hero's live hand
name during play (`handrank.js`, "Name my hand") is the only hand evaluated on
the client.

## State

Every view (WebSocket push, polling fallback, command response) goes through
a *feed* per topic (`js/core/store.js`). Game views carry a `revision` that
only grows; a feed never goes back to an older revision, so a late push can
never overwrite the response of a join or an action and the buttons always
match the server without a reload. Views are rendered per viewer, so the
socket is replaced and every feed reset when the account changes. A new
account's key is shown before the app switches to it: until the key is
acknowledged the account is only *pending* (stored, so a reload keeps it, but
not the session), and any join panel opened meanwhile shows the key again, so a
repaint can never leave the app signed in with no feed following the account.
Accent surfaces (main buttons, selected tabs) use the `--fill*` tokens and
`--on-accent` text, picked for contrast (see "Accent colour"). Tournament players are
taken to their table when the tournament starts, follow table moves, and see
their result when they are knocked out. `GET /v1/me` lists the tables and
tournaments you are in, so the lobby shows "Playing now" and the table shows
your other tables.

## Layout

| Path | Purpose |
|---|---|
| `index.html`, `theme-init.js`, `favicon.svg`, `config.js` | Shell, pre-paint theme and language, logo, API origin |
| `locales/` | One file per language (`en.js` is the reference), see "Languages" |
| `tools/i18n.mjs` | `check` and `sync` of the language files (Node, no dependencies) |
| `app.js` | Start-up, screen mounting, network bar |
| `css/tokens.css` | Design tokens: themes, accent, felts, wood, decks |
| `css/base.css`, `css/shell.css` | Controls, floor, dock |
| `css/lobby.css`, `css/table.css`, `css/pages.css` | Screens |
| `js/core/` | `room` (the room's name, logo and look from `GET /v1/room`), `api` (HTTP, server clock), `live` (WebSocket, backoff, polling), `store` (feeds, assets, account), `session`, `router`, `prefs`, `format` (exact BigInt money, dates and numbers in the active language), `i18n` (messages, plurals, locale), `dom` |
| `css/replay.css` | Replay, hand lists, notes, the table's side pane |
| `js/workers/` | `altcha` (proof-of-work solver, a module worker) |
| `js/rtc/` | `voice` (the table's voice and video chat: WebRTC to the server's SFU, speaking meters) |
| `js/poker/` | `cards`, `geometry` (seat layout), `handrank` (the hero's own live hand hint only), `showdown` (the result, its phases and timing, hand names from the server's data), `replay` (a recorded hand into steps; pure) |
| `js/ui/` | `button` (the one button), `icons` and `chains` (line icons, table glyphs, network logos, explorer links), `tooltip` (info tips), `accent` (the accent picker), `language` (the language picker), `components` (chips, tabs, search, fields and message slots, virtual list, combobox, amount control, toasts), `stage` (the felt, shared by table and replay, patched in place), `motion` (dealing, flips, chips to the pot and winners), `seat`, `hands` (hand lists), `playerpanel`, `notes`, `dock`, `join`, `icons`, `brand`, `qr` (QR encoder), `feedback` (sound, vibration), `agents` (agent keys and setup) |
| `js/screens/` | `lobby`, `table`, `tournament`, `hand` (replay), `player`, `cashier`, `profile`, `notfound` |

## Routes

Paths on the History API, so URLs are clean and indexable. Links are ordinary
`<a href>`s; the router (`js/core/router.js`) handles same-origin clicks
(not with a modifier key, `target` or `download`) and `popstate`, starts each
page at its top and moves keyboard focus to it. A path that is not a route
shows the "not found" screen. Query strings stay (`/cashier/deposit?asset=usdc`).

| Path | Screen |
|---|---|
| `/`, `/cash` | Cash game lobby |
| `/cash/<game>` | A game in the lobby (`<game>` is `GameInfo.id`, e.g. `play-5-10`); quick seat posts `{"game": id}`. A game that is not in the lobby's list is fetched with `GET /v1/games/{id}`, so shared links open however many games run |
| `/tournaments` | Tournament lobby |
| `/tournament/<id>`, `/tournament/<id>/table/<n>` | A tournament, one of its tables |
| `/table/<id>` | A cash table |
| `/hand/<id>` | A hand replay (`?step=<n>` opens at a step) |
| `/player/<id>` | A player (the name works too) |
| `/cashier`, `/cashier/<tab>` | Balances, deposit, withdraw, history |
| `/profile` | Account, settings, my hands, notes |

Every route sets `document.title`, a `<meta name="description">` and a
`<link rel="canonical">` through the DOM (`js/core/meta.js`); the cashier,
the profile and the not-found screen are `noindex`. `robots.txt` keeps
crawlers out of the private pages.

## Replays and who sees which cards

`GET /v1/hands/{id}` returns each seat's `cards` only when the viewer may
see them: their own (sent with their token), those tabled at showdown, and
everyone's once the hand is public (`reveal: "all"`, `history.reveal_after_secs`
after a cash hand, after the *tournament* for a tournament hand). The replay
draws exactly that: your cards from the deal, showdown cards at the result,
card backs for everything else, and everything from the deal once revealed. A
note under the felt says when the rest opens ("Folded cards are revealed in 23
hours"). Signing in or out refetches the hand, since the cards depend on the
viewer.

## Altcha

`POST /v1/accounts`, `POST /v1/tables` and `POST /v1/tournaments` need a solved
[Altcha](https://altcha.org) challenge in the `Altcha` header
(`js/core/altcha.js`). `GET /v1/altcha` answering 404 means the server asks for
none and requests go without the header. The challenge (SHA-256, up to 100,000
tries) is solved in a Web Worker (`js/workers/altcha.js`, a module worker from
the site's own origin, so `script-src 'self'` covers it; `worker-src` falls back
to it). It starts quietly when the sign-up form appears, so it is usually done
before the visitor submits. After submission, "Create my player" becomes
disabled and shows "Creating your player..." until the account is created or
an error appears. A screen-reader status announces the same progress.
A challenge works once, so a proof is renewed after every use, and one the
server calls `altcha_invalid` or `altcha_required` is replaced and the request
retried once. The solver is a compact SHA-256 in plain JavaScript rather than
`crypto.subtle`: in headless Chromium it finds a worst-case solution in about
0.15 s against 0.47 s for 100,000 `subtle.digest` calls (each is asynchronous),
and it also works on pages that are not a secure context. A taken name is
`409 name_taken` and appears under the name field.

## Deploy

Copy the directory to the web root of `https://nlhe.top`. Caddy example:

```caddy
nlhe.top {
	root * /srv/nlhe
	encode zstd gzip
	# Every path that is not a file is the app (the History API routes).
	try_files {path} /index.html
	file_server
	header {
		Content-Security-Policy "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self' https://api.nlhe.top wss://api.nlhe.top; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
		X-Content-Type-Options nosniff
		Referrer-Policy no-referrer
	}
}
```

Voice chat needs a secure context (HTTPS, or `localhost` while testing) and
nothing more from the policy: WebRTC media is not governed by `connect-src`
(the signalling request goes to the API origin, which is already listed). Do
not send a `Permissions-Policy` that disables `microphone` or `camera`. The
server's UDP port (`[voice] udp_bind`) must be reachable from browsers.

To serve the agents' entry points on the site's own domain too, forward
them to the API (they are generated there with its public URL), and give
command-line clients (an agent running `curl` or `wget` on a link it was
handed) the text guide instead of the app: the room's guide at `/`, and a
guide to that game for `/table/<id>` and `/tournament/<id>[/table/<n>]`:

```caddy
	@agents path /llms.txt /skill.md
	reverse_proxy @agents nlh:8080
	@cli {
		method GET HEAD
		path / /table/* /tournament/*
		header_regexp User-Agent (?i)^(curl|wget)
	}
	handle @cli {
		header +Vary User-Agent
		reverse_proxy nlh:8080
	}
```

A room's `logo` and `stylesheet` are paths on this site (or a `data:` image),
so the same policy covers them; put the files next to `index.html`.

The code needs nothing the policy forbids: no inline scripts or styles, no
`eval`, no `innerHTML` and no `style` attributes; geometry is set through
the CSSOM (`element.style.setProperty`), which a CSP does not restrict.
Serve `.js` as `text/javascript`. The API must allow the site origin
(`server.cors_origins = ["https://nlhe.top"]`; the `Altcha` request header is
already in its allowed headers).

`worker-src` is not listed on purpose: the proof-of-work worker is a module
from the site's own origin, which `script-src 'self'` covers (a worker falls
back from `worker-src` to `child-src` to `script-src`). If you add a
`worker-src` or `child-src`, include `'self'`.

The host must answer every path that is not a file with `index.html`
(`try_files {path} /index.html` above), or deep links such as `/hand/<id>` are
404s. Missing assets then come back as `index.html` too; a typo in a file name
shows up as a script or style that does not load. `robots.txt` is a plain file
next to `index.html`.

## Configure

From `old/`, run `node tools/i18n.mjs check` and `node --test tests/*.test.mjs`.
`tools/plurals.json` pins the catalog forms across Node/ICU versions. To adopt
new CLDR rules intentionally, run `node tools/i18n.mjs plurals` with the CI
Node version, review the schema diff, then `sync`, translate and `check`.
Browser formatting still uses the device's `Intl` rules and falls back to `.other`.

`config.js` exports `API_ORIGIN`, `https://api.nlhe.top` by default. Set it
in the deployed copy, never via a URL parameter. Serve each deployment on a
distinct web origin so that accounts cannot cross API environments.

## Behaviour notes

- The account key is kept in `localStorage` (`nlh.session`) and sent only as a
  bearer header; WebSockets authenticate with a single-use ticket.
- If the socket is down, followed topics are polled every 2.5 s while it
  reconnects with jittered backoff; a bar appears only when push is degraded.
- Token amounts are `chips * unit / 10^decimals`, computed exactly with
  `BigInt`; typed token amounts must be a whole number of chips.
- Explorer links come from the server: `GET /v1/assets` gives every asset an
  `explorer_url` (a string, or null when its chain has none). A deposit uses
  its asset's; a withdrawal carries `chain_id`, and any asset of that chain
  names the explorer (`explorerTxUrl` in `js/ui/chains.js`). The link is
  `${explorer_url}/tx/${hash}`, only for an `https` address, and absent when
  the explorer is null.
- The turn clock runs on the server's clock, corrected from the `Date` header.

## Local testing

```sh
nlh --config nlh.toml                      # cors_origins includes http://127.0.0.1:18081
caddy run --adapter caddyfile --config - <<'CADDY'
http://127.0.0.1:18081 {
	root * old
	try_files {path} /index.html
	file_server
}
CADDY
```

Any static server that falls back to `index.html` for paths without a file
works; `python3 -m http.server` does not (deep links would be 404s).

Set `API_ORIGIN` to `http://127.0.0.1:18080` in your local copy and open
`http://127.0.0.1:18081/`.

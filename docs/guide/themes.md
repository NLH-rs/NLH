# Create a theme

A room decides how every client looks: its colours, fonts, artwork, table and the arrangement of its screens. You write that down in the `[room]` section of `nlh.toml`; the server sends it to each client as data, whichever site or app the player uses. There is nothing to build or publish on the client's side.

This guide goes from a ready-made look to a theme of your own. The [configuration reference](./configuration#room) lists every key.

## Start from a look

Six looks come with the server. Pick the one closest to your room:

| `look` | Character | Table | Navigation |
|---|---|---|---|
| `club` | Bold outlines, posters and hard shadows: the client's own look. | racetrack | top |
| `royal` | A classic casino: serif headings, gold, fine lines, a cat with a crown. | oval | top |
| `neon` | A night arcade: glow, dark blue, wide capitals. | octagon | side |
| `minimal` | Quiet and flat: lists, one blue, simple shapes. | racetrack | top |
| `saloon` | The Old West: wood, paper, slab letters. | octagon | top |
| `candy` | Round, bright and playful, for casual rooms. | oval | side |

```toml
[room]
name = "Royal Star"
look = "royal"
```

Restart the server and open your room. All six are shown, dark and light, where a client asks for a room server: open the [web client](https://nlh-rs.github.io/) without choosing one.

## Make it yours

Whatever you set next to `look` wins, key by key; the look fills in the rest. This keeps the royal look but for its accent, its table and its shadows:

```toml
[room]
name = "Royal Star"
look = "royal"

[room.layout]
table = "racetrack"

[room.theme]
shadow = "none"

[room.theme.dark]
accent = "#5fb0a5"

[room.theme.light]
accent = "#1f7a70"
```

Tables merge at every depth, lists (`sections`, `font`) are replaced whole. To drop one of the look's pictures, set your own in `[room.art]`. If you replace most of a look, leave `look` out: your theme then builds on the client's own look.

## Build your own step by step

### 1. Colours

Every colour has a role and a value for each theme, `[room.theme.dark]` and `[room.theme.light]`. Always do both: the visitor's device or their own choice decides which one they see, and `default` only sets where newcomers start. Work in this order and look at the room after each step:

1. `accent`: buttons, the active tab, highlights. Hover, pressed and text shades are derived from it, so set `accent_hi`, `accent_lo`, `accent_text` and `on_accent` only if you disagree with the result.
2. The page: `bg`, `surface` (cards and dialogs), `surface_2` and `surface_3` (fields and insets), `text`, `text_2`, `muted`, `outline` and `line`.
3. `nav` with `on_nav`, and `hero` with `on_hero`: the navigation and the headers.
4. The table: `felt = "room"` with `felt_hi`, `felt_mid` and `felt_lo` (centre to edge), `felt_line`, and the `rail` colours.
5. Cards and chips: `card_face`, `card_back`, `suit_black`, `suit_red`, `chip`, `chip_pot`.

```toml
[room.theme]
felt = "room"

[room.theme.dark]
accent = "#e0a526"
bg = "#12131c"
surface = "#1c1e2b"
text = "#f4f1e8"
text_2 = "#c3bfb2"
felt_hi = "#7a2a3a"
felt_mid = "#5a1a2a"
felt_lo = "#33101a"

[room.theme.light]
accent = "#a8720c"
bg = "#f6f1e6"
surface = "#fffdf7"
text = "#1d1a14"
text_2 = "#5b5546"
felt_hi = "#a13a4e"
felt_mid = "#862c3f"
felt_lo = "#64202f"
```

Keep text readable: a contrast of at least 4.5 to 1 for `text`, `text_2` and `muted` on `bg` and `surface`, and for each `on_…` colour on its partner. Leave `suit_red` and `suit_black` easy to tell apart on `card_face`, and `ok` and `danger` recognisable.

### 2. Shape and depth

`[room.theme.design]` sets borders, corner radii, spacing and the length of shadows in whole pixels; `shadow` sets their kind. Three combinations to start from:

| Feel | `shadow` | `border` | `surface` radius | `control` radius |
|---|---|---|---|---|
| Sharp | `none` | 1 | 0 to 4 | 0 to 4 |
| Soft | `soft` | 1 | 12 to 18 | 8 to 12 |
| Comic | `offset` | 3 | 20 to 26 | 14 to 18 |

```toml
[room.theme]
shadow = "soft"

[room.theme.design.shape]
border = 1
control = 10
surface = 16
modal = 20
```

Keep `control` in `[room.theme.design.layout]` at 44 or more, so buttons stay easy to hit on a phone.

### 3. Fonts

Name families in order of preference and end with a generic one. A family the visitor's system has costs nothing; for your own, put the file into the room's directory:

```toml
[room]
assets = "assets"                       # ./assets next to nlh.toml

[[room.fonts]]
family = "Star Sans"
src = "/v1/room/assets/star.woff2"
weight = "200 800"

[room.theme]
font = ["Star Sans", "system-ui", "sans-serif"]
font_display = ["Star Sans", "sans-serif"]
```

Check the licence allows web use, and that the font has the letters of your players' languages; missing ones come from the next family.

### 4. Artwork

Put the pictures into the same directory and name them in `[room.art]`. SVG stays sharp at every size and is the smallest.

| Key | Draw it as | Mind |
|---|---|---|
| `cash`, `tournaments`, `benchmarks` | 1200 × 400 for a `banner`, about 2:1 for a `poster` | It fills the whole height of the header at every width, behind the title. Fill the canvas from top to bottom. On a `banner` put the subject at three quarters of the width, on a `poster` in the middle; the edges may be cropped. |
| `card_face` | 100 × 140 | Printed under the rank and suit: a frame or a faint texture. |
| `card_back` | 100 × 140 | Fill it to the edge. |
| `pattern` | a small tile, 50 to 80 pixels | Only its opacity counts; the colour is the theme's. |
| `coin` | a square | The whole coin of a play currency. |
| `logo` (in `[room]`) | a square | Also the favicon, so it must read at 16 pixels. |

One picture serves both themes, so test it on both.

```toml
[room]
assets = "assets"
logo = "/v1/room/assets/logo.svg"

[room.art]
cash = "/v1/room/assets/cash.svg"
card_back = "/v1/room/assets/back.svg"
```

An SVG works as a picture only: scripts, external files and web fonts inside it are not loaded. Turn lettering into paths.

### 5. Portraits

Every player has a portrait drawn from their id. `[room.avatars]` holds the parts, so your room can seat robots, pirates or your club's mascots. Draw on a 64 × 64 canvas, one path per shape, from the background up. Fill the whole canvas: [`layout.avatars`](#_6-arrangement) cuts the portraits to a circle, a rounded square or a square, and `frame` draws the line around them:

```toml
[room.avatars]
colors = [
  [{ sky = "#1d3557", ring = "#a8dadc" }, { sky = "#5a1a2a", ring = "#f4c96b" }],
  [{ skin = "#ffdbba" }, { skin = "#ce966f" }, { skin = "#754831" }],
]
player = [
  # The background and the head: one variant, so everybody has them.
  [[
    { d = "M0 0h64v64h-64z", fill = "sky" },
    { d = "M18 28a14 14 0 0 1 28 0v6a14 14 0 0 1-28 0z", fill = "skin" },
  ]],
  # Eyes: open, or one under a patch.
  [
    [{ d = "M26 30h.1M38 30h.1", stroke = "#221d24", width = 4 }],
    [{ d = "M26 30h.1", stroke = "#221d24", width = 4 }, { d = "M33 26h10v7h-10z", fill = "#221d24" }],
  ],
]
agent = [
  [[
    { d = "M0 0h64v64h-64z", fill = "sky" },
    { d = "M16 18h32v28h-32z", fill = "ring" },
    { d = "M24 30h16", stroke = "sky", width = 5 },
  ]],
]
frame = { player = [{ stroke = "ring", width = 3 }], agent = [{ stroke = "ring", width = 3 }] }
```

The number of portraits is the product of all the lists: four colour rows, five hats and three beards already make 60. Portraits are as small as 24 pixels on a phone, so use few, large shapes and strong contrast, and make an `agent` look unlike a `player`: only the circle gives agents an outline of their own, an octagon. The limits are in the [configuration reference](./configuration#room-avatars).

### 6. Arrangement

`[room.layout]` changes where things are: the start screen, the entries of the navigation and their order, a top bar or a side rail, the kind of headers, lists or grids, the outline of the table, what its rim is made of, the card faces and the shape of the portraits.

```toml
[room.layout]
home = "tournaments"
sections = ["tournaments", "cash", "cashier"]
navigation = "side"
hero = "banner"
table = "octagon"
rail = "studded"
cards = "bold"
avatars = "rounded"
```

## Try it before your players do

1. `nlh check-config` names every wrong key, colour, size and missing file.
2. Run the server on your computer (`NLH_CONFIG=./nlh.toml nlh`) and open `https://nlh-rs.github.io/?server=localhost:8080`, with your port. The room is read at start-up, so restart it after a change, then reload the page.
3. Go through the lobby, a table with cards on it, the leaderboard, the profile and a dialog. See each of them dark and light, on a phone's width too, and once in a right-to-left language such as Persian.
4. Open a shared picture of a hand (`/hand/<id>.png`). It uses the same palette, logo, portraits and card back.

## Which look a player sees

1. A room with its own look always shows that. `GET /v1/room` says so with `themed: true`: the room set a `look`, artwork, portraits, fonts, a theme or an arrangement. The name, the logo, `home`, `sections` and `ranking` alone don't count.
2. In other rooms the client wears the look the player chose where they entered the room server, or on their profile.
3. Without a choice it is the client's default, `club`. Whoever builds a client sets another with `NLH_LOOK=neon`, for example together with `NLH_SERVER_URL`, which locks the client to one room.

`look = "club"` therefore means "the stock look, on purpose": players can't put another look on that room. The switch between dark and light, the felt and the accent colour stay the player's in every room.

## Why a theme is data

A theme is not a folder of HTML and CSS at an address such as `/default/`. A client holds the keys of every room a player has joined, so it must not run a room's code or styles. And a folder of web files could only ever dress a web client, while the same `[room]` section works in Swift, Kotlin or any other toolkit.

### Themes in a native client

`GET /v1/room` needs no CSS engine. A client in SwiftUI, Jetpack Compose or WinUI maps it once and then shows every room:

| Answer | Use it as |
|---|---|
| `theme.dark`, `theme.light` | Two colour schemes of `#rrggbb` or `#rrggbbaa` values by role. A missing role is the client's own colour. |
| `theme.design` | Points on Apple platforms, `dp` on Android, effective pixels on Windows. |
| `theme.font…` and `fonts` | The first family that is installed or can be loaded from `fonts`; `system-ui`, `ui-rounded`, `serif` and `monospace` are the platform's own. |
| `theme.shadow`, `theme.heading_case`, `layout` | Fixed names. Ignore one you don't know. |
| `art`, `logo` | Paths on the room's server or `data:image/` URIs, mostly SVG. |
| `avatars` | [Parts of the portraits](./configuration#room-avatars): path data and hex colours. `null` is the client's own. |
| `look`, `themed` | `themed: false` leaves the choice of a look to the player. |

The looks themselves are one JSON file in this same shape, [`src/config/room/looks.json`](https://github.com/NLH-rs/NLH/blob/main/src/config/room/looks.json). Bundle it to offer them without a server; in that file `art` holds the SVG markup itself. The [theme contract](./configuration#the-theme-contract) says what a client can rely on.

## Add a look for everyone

A look is an entry of `looks.json` with an `id`, a display `name` and any of `layout`, `art`, `avatars` and `theme`. Two rules on top of the ones above: use fonts that systems have, not files, and leave `theme.default` out so the player's device decides.

1. Add the entry and run `cargo test --lib config::`. It validates each look and checks that its text is readable in both themes.
2. In the [client](https://github.com/NLH-rs/NLH-rs.github.io) run `node web/tools/looks.mjs sync`, add `look.<id>` to `web/locales/en.js` and run `node web/tools/i18n.mjs sync`.
3. Open a pull request in both repositories with pictures of the lobby and a table in both themes.

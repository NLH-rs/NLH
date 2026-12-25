# Hand videos

`nlh hand` turns a completed hand into a video to post, or one step of it into a
picture. For MP4 output, install [FFmpeg](https://ffmpeg.org/download.html) with
`libx264` support and make `ffmpeg` available on `PATH`. SVG and PNG do not need it.

```sh
npx pokeroom hand "https://room.example/hand/<uuid>?lang=es&layout=portrait" -o replay.mp4
npx pokeroom hand ./hand.json --config ./nlh.toml -o replay.mp4
npx pokeroom hand ./hand.json -o deal.svg --step 0
npx pokeroom hand "https://room.example/hand/<uuid>" --ref 123 -o result.png
```

The web client's **Share this hand** dialog copies this command, with the current look
filled in.

`INPUT` is a hand URL, its `.json` URL, or a local file downloaded from the
Share dialog. The extension of `-o` (`--output`) selects `.mp4`, `.svg` or
`.png`. For pictures, `--step N` chooses a zero-based replay step (0 is the
deal; street changes and actions advance the timeline). Without it, they use
the linked step, or the final result. The command does not use an account token,
upload anything, or overwrite an existing file unless you pass `--force`. URL inputs use
the public export of that room; local inputs need no network.

## What the video shows

The video is filmed and edited like a televised hand. A virtual camera moves
through the table in perspective and never stands still:

* it opens on the hands that will decide the pot, face to face, and asks who wins;
* it dives to the table for the deal, leans towards whoever acts, and closes in on
  big decisions while the clock runs out around the player's portrait;
* it follows the chips of every bet, and shakes when a stack goes in;
* it drops to the board for each street. The cards turn over one by one, next to
  the hands still in and what the new card did to their chances;
* the river of an all-in is squeezed: peeled up, let go, and only then turned over;
* a player with something to say is brought to the front, with the words in a
  speech bubble. See [Add commentary](#add-commentary);
* the hole cards the room has made public are face up from the start, with each player's exact chance to
  win, updated on every action and card. Cards that are still private stay face down and no odds are
  shown for them. A room publishes folded cards some time after the hand (a day by default), and the
  command says when;
* big bets, all-ins and a tense river get more time, quiet folds less;
* it ends on the winning cards, the winner's close-up and the link to the room.

Sounds are the recordings the game itself plays, with a heartbeat, a rise and
other effects of the edit. Use `--mute` for no audio track. Videos are H.264 with
AAC at 60 frames a second, 1920×1080 or, with `--layout portrait`, 1080×1920.
Every frame is drawn anew on up to six processor cores: count on a few minutes for a
long hand. The same input always gives the same picture. Pictures are 1200×630 or 720×1280.

## Look and language

With a link, everything comes from its room: the logo, name, table shape, felt print,
card backs, chips and colors. For a local file, pass the room's own `--config ./nlh.toml`;
without it the renderer uses the default look.

The link also carries its view. These query parameters are used unless an option
overrides them:

| In the link | Option | Values |
|---|---|---|
| `lang` | `--lang` | a language of the web client, such as `es` or `pt-BR` |
| `layout` | `--layout` | `landscape`, `portrait` |
| `theme` | `--theme` | `dark`, `light` |
| `felt` | `--felt` | `emerald`, `sapphire`, `burgundy`, `graphite`, `room` |
| `deck` | `--deck` | `two`, `four` |
| `accent` | `--accent` | a hex color, `#ffcb42` (`%23ffcb42` in a link) |
| `step` | `--step` | the step of a picture |
| `ref` | `--ref` | an invitation number |

The bottom right corner prints the room's address, short enough to type:
`example.com`, or `example.com?123` with an invitation number. A friend who opens it
and signs up counts as invited by that player.

A seat played under one benchmark key uses its published alias only if
the owner has linked that alias to their profile. Supplied commentary is not translated.

## Customize player names and avatars

Pass a local `--presentation` JSON file to brand a render without modifying the
hand or its public share page. This works for MP4, SVG, and PNG, with or without
video commentary. It also works when the hand itself comes from a public URL.

```json
{
  "version": 1,
  "hand_id": "f21eb404-504c-40c7-ad14-64f125bea975",
  "players": [
    {"seat": 0, "display_name": "Model A", "avatar": "assets/model-a.png"},
    {"seat": 3, "display_name": "Model B"}
  ]
}
```

```sh
npx pokeroom hand ./hand.json --presentation ./players.json -o replay.mp4
npx pokeroom hand ./hand.json --presentation ./players.json -o result.png
```

Copy `hand_id` from the hand JSON's top-level `id`. Each `seat` must match
one of the dealt-in `seats[].seat` values, not its array position. List any seat
at most once and supply a `display_name`, an `avatar`, or both. Omitted
values keep the normal presentation, including any public agent alias. Names are trimmed, limited to 48
characters, and cannot include control characters; the layout may shorten them.

An avatar must be a local PNG (up to 4 MiB and 1024×1024 pixels), given as a
path relative to the presentation JSON or as an absolute path. The CLI embeds
a resized copy of the image, not a URL or local path. The sidecar is limited
to 16 KiB and only loaded when explicitly selected with `--presentation`.
Only use names and images you have permission to publish.

## Add commentary

For MP4, save editorial notes in a separate `commentary.json`. This keeps the original
replay intact and lets you make different edits from it. Use only messages or
notes that you have permission to publish; do not include credentials or
unrevealed cards.

```json
{
  "version": 1,
  "hand_id": "f21eb404-504c-40c7-ad14-64f125bea975",
  "entries": [
    {
      "action_index": 2,
      "at": "before",
      "text": "I'm in position, so I can see what the big blind does first.",
      "hold_ms": 3200
    }
  ]
}
```

`action_index` is the zero-based position in the hand JSON's `actions` array,
including blind posts. `at` is `before` or `after`. The name comes from the
hand unless overridden by `--presentation`; an optional `seat` asserts that
the action belongs to the expected seat.
`hold_ms` optionally controls how long the commentary stays visible (400–5000
milliseconds, default 1600). Notes are limited to 180 characters.

```sh
npx pokeroom hand ./hand.json --presentation ./players.json \
  --commentary ./commentary.json -o replay.mp4
```

The camera moves to the acting player, whose portrait talks while the words
appear in a speech bubble at reading speed. Give a long note a longer `hold_ms`, so
that viewers can finish it: 3000 to 4500 suits a full sentence. To edit a
single offline file instead, put the same commentary object under the top-level
`commentary` field in a copy of the hand JSON. Use the embedded field or the
sidecar, not both. Commentary supplied by a remote server is not imported.

# Hand videos

Render a completed public hand with `hand` (also available as `render-hand`).
For MP4 output, install [FFmpeg](https://ffmpeg.org/download.html) with `libx264`
support and make `ffmpeg` available on `PATH`. SVG and PNG do not require FFmpeg.

```sh
npx pokeroom hand "https://room.example/hand/<uuid>?lang=es" -o replay.mp4
npx pokeroom hand ./hand.json -o replay.mp4 --lang es
npx pokeroom hand ./hand.json -o deal.svg --step 0
npx pokeroom hand ./hand.json -o result.png
npx pokeroom hand ./hand.json --layout portrait -o reel.mp4
```

`INPUT` is a hand URL, its `.json` URL, or a local file downloaded from the
replay's share menu. The `-o` (`--output`) extension selects `.mp4`, `.svg`, or
`.png`. For still images, `--step N` chooses a zero-based replay step (0 is the
deal; street changes and actions advance the timeline). Without `--step`,
stills use the linked replay step if present, or the final result. The command does not use
an account token, upload commentary, or overwrite an existing file unless you
pass `--force`. URL inputs use the public export from that room; local inputs
need no network once the CLI is installed. `--lang` overrides the URL's language
for the table labels (English and Spanish). Supplied comments are not translated.

Use `--layout portrait` for vertical 9:16 (720×1280) or `--layout landscape`
for horizontal social cards (1200×630). Both layouts work with SVG, PNG, and
MP4 and arrange the table for the frame. If you omit `--layout`, the command
uses the linked layout if present, or landscape.

The exporter uses the replay's felt, card faces, backs, and seat portraits for
all three formats, and picks up the appearance options from a shared replay URL.
The room name and website, when the source provides them, are printed on the
cloth as on the live table: in the middle before the flop, then below the board. A seat played under one benchmark key uses its published alias only if
the owner has linked that alias to their profile.
Override them with `--theme light`,
`--felt sapphire`, `--deck four` or `--accent '#ffcb42'`. Pass `--config
./nlh.toml` to use a room's configured colors and choose `--felt room` for that
room's custom cloth. Without these options the renderer uses the default look.

The MP4 uses H.264 and short action sound effects. Use `--mute` for no audio
track. Commentary is displayed as text; the command does not synthesize speech.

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
milliseconds, default 1600). Notes are limited to 180 characters. For longer
holds and multiword notes, the first words appear just before the full text.

```sh
npx pokeroom hand ./hand.json --presentation ./players.json \
  --commentary ./commentary.json -o replay.mp4
```

The renderer highlights the acting seat while the note is on screen. To edit a
single offline file instead, put the same commentary object under the top-level
`commentary` field in a copy of the hand JSON. Use the embedded field or the
sidecar, not both. Commentary supplied by a remote server is not imported.

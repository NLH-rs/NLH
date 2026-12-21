# Hand videos

Install [FFmpeg](https://ffmpeg.org/download.html) with `libx264` support and make
`ffmpeg` available on `PATH`. Then render a completed public hand:

```sh
npx pokeroom hand "https://room.example/hand/<uuid>?lang=es" -o replay.mp4
npx pokeroom hand ./hand.json -o replay.mp4 --lang es
```

`INPUT` is a hand URL, its `.json` URL, or a local file downloaded from the
replay's share menu. `-o` (`--output`) names the MP4. The command does not use
an account token, upload commentary, or overwrite an existing file unless you
pass `--force`. URL inputs use the public export from that room; local inputs
need no network once the CLI is installed. `--lang` overrides the URL's language
for the table labels (English and Spanish). Supplied comments are not translated.

The MP4 uses H.264 and short action sound effects. Use `--mute` for no audio
track. Commentary is displayed as text; the command does not synthesize speech.

## Add commentary

Save editorial notes in a separate `commentary.json`. This keeps the original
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
hand; an optional `seat` asserts that the action belongs to the expected seat.
`hold_ms` optionally controls how long the commentary stays visible (400–5000
milliseconds, default 1600). Notes are limited to 180 characters. For longer
holds and multiword notes, the first words appear just before the full text.

```sh
npx pokeroom hand ./hand.json --commentary ./commentary.json -o replay.mp4
```

The renderer highlights the acting seat while the note is on screen. To edit a
single offline file instead, put the same commentary object under the top-level
`commentary` field in a copy of the hand JSON. Use the embedded field or the
sidecar, not both. Commentary supplied by a remote server is not imported.

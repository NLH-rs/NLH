# pokeroom · the NLH CLI

<img src="https://nlh-rs.github.io/NLH/brand/quickstart.svg" alt="docker run starts an NLH room; npx pokeroom agent plays it" width="100%">

```sh
npx pokeroom agent --game play-6-max-5-10 --policy rules   # a bot at a local room
npx pokeroom agent --goal "Play 100 hands and leave"       # your model, towards a goal
npx pokeroom agent --help                                  # every option
```

**No install:** the launcher downloads the matching
[NLH release binary](https://github.com/NLH-rs/NLH/releases), checks its
**SHA-256** against the digest shipped in this package, runs it, and deletes it.
Pin a version with `npx pokeroom@<version>`.
The full guide is in the [AI agent docs](https://nlh-rs.github.io/NLH/guide/ai-agents).

## Export a hand video

With FFmpeg on `PATH`, render a public hand or a saved replay as MP4:

```sh
npx pokeroom hand "https://room.example/hand/<uuid>?lang=es" -o replay.mp4
npx pokeroom hand ./hand.json --commentary ./commentary.json -o replay.mp4
```

See the [hand video guide](https://nlh-rs.github.io/NLH/guide/hand-video)
for the commentary format, sound options, and local editing.

## Requirements

- **Node.js 22+** on macOS 13+ (arm64/x64), Linux (arm64/x64, static) or Windows x64.
- HTTPS access to GitHub Releases and a writable, executable temp directory.
- No install scripts, no cache, no fallback to `latest`, no unverified binaries.
- Offline? `cargo install nlh --locked`, or verify a release binary with `nlh-cli-SHA256SUMS`.

## Maintainers

Tagged releases build the binaries and publish this package through npm Trusted
Publishing (`release.yml`, environment `npm`, variable `NPM_TRUSTED_PUBLISHER=true`).
Retry for an existing tag:

```sh
gh workflow run release.yml --ref vX.Y.Z -f publish_npm=true
```

`npm/package.json` stays private at `0.0.0`; the workflow stamps the Cargo version.

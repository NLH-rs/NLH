# NLH club client

Run `node web2/build.mjs --check` from the repository with Node 24 or newer.
Then run `node --test web2/tests/*.test.mjs`. No npm installation is needed.

Serve **`web2/dist/`** at the origin root, falling back to `/index.html` for
SPA routes. The build replaces `dist/`; do not store deployment data there.
Publish the versioned `club-<version>/` folder and favicon before replacing
`index.html`. Keep previous assets until old tabs no longer need them.
For a standalone static release, bump `web2/VERSION` and tag
`web2-v<version>`. This does not publish the Rust crate or the server image.
Never reuse a published asset path, including after shared runtime changes.

The client uses the same origin, session storage, API settings (`web/config.js`),
wallet handling and live game protocol as the original client. For another room,
set the trusted API origin before building and follow the [server and CSP
instructions](../web/README.md). Changing the **site** origin does not migrate
account keys. No third-party scripts, fonts or image hosts are required.

## Club changes

Files under `web2/js` replace the corresponding shared modules during assembly.
Keep club-only copy in `messages.json`, keyed by locale and then message ID.
The builder merges these entries before checking all 20 dictionaries.

Profile keeps the private agent prompt and the invitation separate. Only the
private prompt may contain an agent key. When changing money modes, check
both previews and both clipboard actions, including after switching back.
The live catalog keeps unchanged tickets mounted. Tournament prize figures
exclude fees and project the full field for automatic starts. Hosted events
use the minimum playable field until the actual pool is known.

## Social cards

Set `NLH_WEB_ORIGIN` to the public site origin when building for a host
other than `https://nlhe.top`. The default entry includes the large social
card before JavaScript runs. To give crawlers route-specific titles, use
these rewrites in the static site handler before the SPA fallback (Caddy):

```caddy
@previewHand path /hand/*
@previewTable path /table/* /cash/* /tournament/*/table/*
@previewTournament path /tournament/*
route {
    rewrite @previewHand /hand.html
    rewrite @previewTable /table.html
    rewrite @previewTournament /tournament.html
    try_files {path} /index.html
    file_server
}
```

Publish all four HTML files. Each uses the same app and large image; no
account or private hand details are included. Regenerate the image after
artwork changes with `rsvg-convert web2/share.svg > web2/art/share.png`.

The build combines the shared browser runtime, base controls, tokens and
13 language packs with the new shell, catalog, seat sheet, artwork, screen
styles and seven more translations. `build.mjs` registers the extra languages
in the pre-paint loader and the runtime. `--check` validates the complete
catalog against the English keys, placeholders and pinned plural forms.

The masthead includes a language menu and a light/dark switch. Profile also
offers automatic theme selection. **Play money** in the lobby changes the
catalog and balances, not existing seats. Always check the token and network
in the seat sheet, especially when following a direct game link.

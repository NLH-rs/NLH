# NLH web client

This self-contained directory is the default client for the website and
native apps. It contains the runtime, API configuration, styles and artwork.

Run `node web/build.mjs --check` from the repository with Node 24 or newer.
Then run `node --test web/tests/*.test.mjs`. No npm installation is needed.

Serve **`web/dist/`** at the origin root, falling back to `/index.html` for
SPA routes. The build replaces `dist/`; do not store deployment data there.
Publish the versioned `club-<version>/` folder and favicon before replacing
`index.html`. Keep previous assets until old tabs no longer need them.
For a standalone static release, bump `web/VERSION` and tag
`web-v<version>`. This does not publish the Rust crate or the server image.
Never reuse a published asset path.

Set the trusted API origin in `web/config.js` before building. Allow the site
in `server.cors_origins` and the API's HTTPS and WSS origins in your site's
`connect-src` policy. Changing the **site** origin does not migrate
account keys. No third-party scripts, fonts or image hosts are required.

## Languages

Edit `web/locales/en.js`, then run `node web/tools/i18n.mjs sync` and
translate the new entries in each dictionary. `--check` validates all 20
languages, including placeholders and the pinned plural forms in
`web/tools/plurals.json`. Keep `web/js/core/i18n.js` and `web/theme-init.js`
in sync when adding a language.

## Interaction checks

Check `/cashier/balances`, `/cashier/deposit`, `/cashier/withdraw`, and
`/cashier/history` on a narrow and a wide viewport. With a delayed account
response, each route should show a loading state before its content. On
withdrawal, test saving and forgetting a payout address separately from
sending a withdrawal, including with a right-to-left language.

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
artwork changes with `rsvg-convert web/share.svg > web/art/share.png`.

The masthead includes a language menu and a light/dark switch. Profile also
offers automatic theme selection. **Play money** in the lobby changes the
catalog and balances, not existing seats. Always check the token and network
in the seat sheet, especially when following a direct game link.

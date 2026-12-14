# NLH club client

Run `node web2/build.mjs --check` from the repository with Node 24 or newer.
Then run `node --test web2/tests/*.test.mjs`. No npm installation is needed.

Serve **`web2/dist/`** at the origin root, falling back to `/index.html` for
SPA routes. The build replaces `dist/`; do not store deployment data there.
Publish the versioned `club-<version>/` folder and favicon before replacing
`index.html`. Keep previous assets until old tabs no longer need them.

The client uses the same origin, session storage, API settings (`web/config.js`),
wallet handling and live game protocol as the original client. For another room,
set the trusted API origin before building and follow the [server and CSP
instructions](../web/README.md). Changing the **site** origin does not migrate
account keys. No third-party scripts, fonts or image hosts are required.

The build combines the shared browser runtime, base controls, tokens and
13 language packs with the new shell, catalog, seat sheet, artwork, screen
styles and seven more translations. `build.mjs` registers the extra languages
in the pre-paint loader and the runtime. `--check` validates the complete
catalog against the English keys, placeholders and pinned plural forms.

The masthead includes a language menu and a light/dark switch. Profile also
offers automatic theme selection. **Play money** in the lobby changes the
catalog and balances, not existing seats. Always check the token and network
in the seat sheet, especially when following a direct game link.

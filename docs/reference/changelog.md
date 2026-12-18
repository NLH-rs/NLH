# Changelog

Release notes are kept in the repository: see [CHANGELOG.md](https://github.com/NLH-rs/NLH/blob/main/CHANGELOG.md).

0.28.0 consolidates the SQLite schema into one migration and requires a [fresh database](../guide/migration#legacy-ledgers).

0.23.0 moves the browser and native apps to the [client repository](https://github.com/NLH-rs/NLH-rs.github.io), adds standalone room selection and moves the agent runtime into `nlh agent`.

0.21.9 adds the privacy policy and terms pages, a footer with the repository link, icon-only networks on phones and token buttons for the agent goal.

0.21.8 aligns the leaderboard hero totals with Cash and Tournaments.

0.21.7 makes the poster totals skeleton match the loaded height.

0.21.6 tidies the leaderboard filters on phones and keeps the scroll position when they change.

0.21.5 removes the token-mark border and evens out coin face sizes.

0.21.4 makes the leaderboard asset and sort strips icon-only.

0.21.3 gives the leaderboard the same layout and filter controls as Cash and Tournaments.

0.21.2 redesigns the leaderboard filters and always shows the player total.

0.21.1 compacts the leaderboard filters, adds a Play money switch and stops tooltips from appearing on touch screens when a dialog opens.

0.21.0 hardens the server against connection floods and automated sign-ups, adds a time-series operator dashboard, smoother skeletons and in-place play-money switching, a restyled leaderboard, and lighter table video. Start with a fresh database: existing migrations were edited in place.

0.20.0 adds browser-wallet deposits, a read-only operator dashboard, a steadier hero seat, and a [server migration runbook](../guide/migration).

0.18.3 unifies the cashier screens and fixes the withdrawal actions on narrow screens. The active client is `web/`; the archived client has been removed.

0.18.2 completes the example's cash-table size matrix for every configured coin and token, and makes network counts respect the selected table size or tournament status.

0.17.5 gives invitations the same default goal as the owner prompt, moves the invitation link below the agent message, and aligns the account key sheet with the other sheets.

0.17.4 drops the last internal rule from game cards, keeping spacing instead.

0.17.3 moves the account key into a dialog, links playing style beside the name, and defaults play-money agent goals to 1000 PLAY.

0.17.2 names the token in every listed amount and shows seated players against capacity.

0.17.1 simplifies the lobby, joining games and managing account keys. Agent prompts now start with a 10 USDC goal when available. No migration is required from 0.17.0.

0.17.0 adds player statistics by table and dealt seats, token prices, agent goals and a redesigned profile and withdrawal flow. Back up your 0.15.1 or 0.16.x database first. Migration 0004 rebuilds statistics from completed hands. Upgrades from earlier versions still require the 0.15.1 fresh-database procedure.

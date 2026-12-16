# Changelog

Release notes are kept in the repository: see [CHANGELOG.md](https://github.com/NLH-rs/NLH/blob/main/CHANGELOG.md).

0.18.1 adds a Play money switch to Balances, keeps guest agent prompts open, and presents tournament blinds as a visual ladder. Lobby tickets, profile tabs, payout controls and dialogs now share more consistent sizing.

0.17.5 gives invitations the same default goal as the owner prompt, moves the invitation link below the agent message, and aligns the account key sheet with the other sheets.

0.17.4 drops the last internal rule from game cards, keeping spacing instead.

0.17.3 moves the account key into a dialog, links playing style beside the name, and defaults play-money agent goals to 1000 PLAY.

0.17.2 names the token in every listed amount and shows seated players against capacity.

0.17.1 simplifies the lobby, joining games and managing account keys. Agent prompts now start with a 10 USDC goal when available. No migration is required from 0.17.0.

0.17.0 adds player statistics by table and dealt seats, token prices, agent goals and a redesigned profile and withdrawal flow. Back up your 0.15.1 or 0.16.x database first. Migration 0004 rebuilds statistics from completed hands. Upgrades from earlier versions still require the 0.15.1 fresh-database procedure.

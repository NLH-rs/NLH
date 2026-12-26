# Testing

## Unit and integration tests

These are exactly the checks CI runs (Rust 1.100.0, plus a build on the minimum supported 1.95.0):

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo package --locked                 # the published crate builds from its own contents
```

On the minimum supported Rust version (the `msrv` job):

```sh
rustup toolchain install 1.95.0 --profile minimal
cargo +1.95.0 check --locked --all-targets
```

The poker engine is pure: time, decks and randomness are explicit (hands are scripted in unit tests through test-only constructors), so every rule is replayable. The unit tests live next to the code (`src/**`); the integration tests in `tests/api/` drive the real HTTP router in-process against an in-memory database and cover accounts, cash tables, tournaments, deposits and withdrawals (against mock Payroof and RPC servers), error shapes and request fuzzing. The test helper solves the proof of work for every request to a guarded endpoint with its own small solver (the `altcha` suite checks the protocol, replay, expiry and tampering). The `players`, `games` and `history` suites cover unique names, notes, game ids and the hand history with its reveal policy, and `cash` has the regression tests for idle tables showing an old hand. Three more suites cover AI agents and voice: `agents` (agent keys and their scope, `agent_key_forbidden`, the `agent` mark on seats and the `GET /v1/me/turns` long poll), `mcp` (the MCP server in both protocol styles, headers, origins, tool results and errors, `/llms.txt` and `/skill.md`) and `voice` (signalling over HTTP and real media through the relay on loopback, with in-process WebRTC clients standing in for browsers). Two suites belong to the earlier features: `revenue` (rake math and caps, preset overrides, tournament fee lifecycle, withdrawal fees, the admin revenue and treasury reports, with the books asserted balanced after each scenario) and `ws` (real WebSocket clients against a live listener: snapshots equal to REST, hole-card privacy, coalescing, tickets, topics, limits, close codes, ping timeouts and graceful shutdown).

To run a subset, filter by name, for example `cargo test --locked poker::` or `cargo test --locked --test api cash`.

## End-to-end simulation (Docker, Anvil, Payroof)

`e2e/` contains a Docker Compose stack (project `nlh-e2e`) and a standalone Rust harness, `nlh-e2e`, that exercises the whole money path against a local chain:

```text
anvil (chain 31337, 1s blocks) <-- payroof (watches deposits, signs webhooks) --> nlh
        ^                                                                          |
        +------------------------ nlh hot wallet pays withdrawals ----------------+
```

Prerequisites: `docker` with the compose plugin, a Rust toolchain, `openssl`, and a Payroof image (CI uses `ghcr.io/payroof/payroof:0.9.1`; locally, build one and tag it `payroof:local`, or set `PAYROOF_IMAGE`). The Foundry image used for Anvil is pulled if missing. Works on macOS and Linux.

```sh
e2e/run.sh                                           # everything, default simulation
e2e/run.sh --players 20 --duration-secs 90 --seed 42 --tournaments 2
E2E_KEEP=1 e2e/run.sh ...                            # leave the stack running afterwards
E2E_UNTIL=bootstrap e2e/run.sh                       # stop after the Payroof bootstrap (no nlh build)
NLH_IMAGE=nlh:ci PAYROOF_IMAGE=ghcr.io/payroof/payroof:0.3.2 e2e/run.sh --players 40 --duration-secs 240   # as in CI
```

Arguments are passed to `nlh-e2e simulate` (`--help` lists them: `--seed`, `--players`, `--duration-secs`, `--drain-secs`, `--tournaments`, `--no-fuzz`, ...). The simulator prints its seed first; reuse it with `--seed` (only the players' choices are reproducible).

`run.sh` goes through these phases:

1. build the harness and the nlh image (the root `Dockerfile`) and reset any old stack;
2. start `anvil`, deploy a test ERC-20 (`TUSD`, 6 decimals) and fund the payers and the hot wallet;
3. render the Payroof config and start `payroof`;
4. `bootstrap-payroof`: create a `create2` project (`PROJECT_MODE=bip32` for the other kind) with keys from a random mnemonic, and a webhook pointing at `http://nlh:8080/v1/payroof/webhook`;
5. render `nlh.toml` from `e2e/nlh.e2e.toml` (secrets go in the environment) and start `nlh`;
6. `simulate`.

What the simulation does: concurrent players top up with random ETH and TUSD amounts (including dust and sub-unit amounts), quick-seat or join cash tables with random legal actions, rebuy, leave mid-hand, simulate dropped connections, play lobby and director-created tournaments (single and multi-table), follow tables, tournaments, the lobby and their account over WebSocket as bots (the pushed state is checked against REST), request valid, invalid and cancelled withdrawals, use auto-withdraw, and fuzz the API with malformed bodies, bad auth, stale revisions, oversized bodies and forged webhooks.

The e2e server configuration enables the house revenue, so the run also verifies the money the house earns: rake is taken at settlement and tournament fees at the start, withdrawal fees are booked on confirmation, `GET /v1/admin/revenue` agrees with what the simulation observed, and the treasury invariant, now including revenue, holds throughout.

Invariants checked: no 5xx ever; `GET /v1/admin/treasury` reports `invariant_ok` every 3 seconds and at the end (the details of the checks are listed in [`e2e/README.md`](https://github.com/NLH-rs/NLH/blob/main/e2e/README.md)); per asset `receipts = balances + withdrawals (confirmed or held, including fees)`; play money is conserved; every confirmed withdrawal has a receipt on chain and the recipient's balance grew by exactly `chips * unit`; deposits credit `floor(amount / unit)` chips with `amount % unit` as dust.

Output: `e2e/target/report.json` (counters, status histogram, seat histogram, tournament and deposit logs, failures) and `e2e/target/logs/` (build logs, `simulate.log`, and every container log on failure). The exit status is non-zero on any failure, and the stack is removed on exit (`docker compose down -v`) unless `E2E_KEEP=1` and the run passed. Generated keys and tokens live in `e2e/target/run/` and are regenerated on every run.

The harness crate has its own checks, also run by CI:

```sh
cargo fmt --manifest-path e2e/Cargo.toml -- --check
cargo clippy --manifest-path e2e/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path e2e/Cargo.toml --locked
```

## Container smoke test

CI also builds the image and checks it the way you would:

```sh
docker build -t nlh:ci .
docker run --rm nlh:ci --help
docker run -d --read-only -p 127.0.0.1:8080:8080 nlh:ci
curl -s localhost:8080/healthz          # {"status":"ok"}
docker inspect --format '{{.Config.User}}' nlh:ci    # 65532:65532
```

## Documentation

```sh
cd docs
npm ci
npm run docs:build        # fails on dead links
npm run docs:dev          # live preview
```

The build runs in CI on every change and the site is published to GitHub Pages from `main`.

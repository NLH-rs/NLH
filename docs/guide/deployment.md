# Deployment

## Operator dashboard

Open `/admin` (or `/#/admin` on a standalone client) and enter the server's `NLH_ADMIN_TOKEN`.
Use a strong, randomly generated token and HTTPS (or a private tunnel). The
dashboard keeps the token in memory until you lock it, leave the page, or
reload. It uses the configured API origin and only makes GET requests to
`/v1/admin/treasury`, `/v1/admin/withdrawals`, `/v1/admin/revenue`, and
`/v1/admin/deposits`. It does not need a player account.

If the browser and API use different origins, permit the web client's origin
in `server.cors_origins`. Configure the proxy to forward GET and CORS OPTIONS
for those four paths, keep any other admin paths blocked, and return
`Cache-Control: no-store` for admin responses. Do not log authorization headers.
If the admin API is private, open the dashboard from a trusted web deployment
that can reach that private API; you do not need to publish admin endpoints.

Already running a room? See [Upgrades and migration](./migration) for a single-writer cutover, including backups, player downtime and payment reconciliation.

## Drain before restarting

Announce the maintenance window and ask players not to send deposits. Use
the admin token on a private listener or over a private tunnel. Don't
publish this write endpoint through the public proxy. For example, on the
server with `NLH_ADMIN_TOKEN` already in the shell environment:

```sh
admin_url=http://127.0.0.1:8080/v1/admin/drain
curl --fail-with-body -sS "$admin_url" -H "Authorization: Bearer $NLH_ADMIN_TOKEN" \
  -X PUT -H 'Content-Type: application/json' -d '{"draining":true}'
curl --fail-with-body -sS "$admin_url" -H "Authorization: Bearer $NLH_ADMIN_TOKEN"
```

1. Poll that GET until `ready_to_stop` is `true`. Cash tables finish their
   live hands under the normal action clocks but deal no more. Already
   running tournaments play to their normal settlement, including new
   hands, so plan for the longest tournament; there is no forced finish
   or deadline. Players can still leave a cash table, unregister from a
   tournament that hasn't started, or have its owner cancel it.
2. Keep the webhook reachable during the drain and maintain Payroof
   delivery/retries across the short outage. The drain refuses signups,
   new games, seats, rebuys, registrations and starts. Deposit-address
   requests, payout settings and new withdrawal requests are also
   refused (`503 draining`). Previously issued addresses still accept
   on-chain transfers, and valid confirmed webhooks still credit them.
   Pending withdrawals retain their holds and can still be cancelled;
   the worker does not sign them until service resumes. Already-signed
   withdrawals are tracked and may rebroadcast the same bytes. Cash-outs
   and prizes still follow each player's auto-withdraw settings; any
   automatic payout is queued as pending but not signed during drain.
3. Check treasury and outstanding payment statuses if the room handles
   real money. `ready_to_stop` describes **gameplay**, not an empty
   ledger or a stopped webhook. Seated stacks, unopened registrations,
   balances and payout state persist in SQLite. Stop the old instance
   with `SIGTERM`, wait for it to exit, and use the single-writer cutover
   and backup procedure in [Upgrades and migration](./migration). Start
   the replacement on the same current database with the payment
   configuration intact, verify readiness and reconcile any webhook
   deliveries and payouts from the window.

Drain does not change `/readyz` or shut down the listener. It is local to
the process and off after restart. To abort before stopping, send the same
PUT with `{"draining":false}`. If a PUT times out, check GET before deciding
whether to retry.

## The image

`ghcr.io/nlh-rs/nlh:0.41.0` (each release publishes its version and updates `latest`, for `linux/amd64` and `linux/arm64`) is built `FROM scratch`: one static musl binary at `/usr/local/bin/nlh` plus two directories. There is no shell, no `curl` and no CA bundle (outbound HTTPS uses compiled-in roots).

* Runs as user `65532:65532`. `/data` is the working directory and a `VOLUME`, owned by that user, so a fresh **named** volume inherits the right ownership. For a bind mount, `chown 65532:65532` the directory.
* `NLH_BIND=0.0.0.0:8080` is preset and port 8080 is exposed, as are `3478/udp` and `3478/tcp` for [voice chat](./voice) (nothing listens there until voice has a public address). Without `NLH_CONFIG` the built-in defaults serve play chips and keep the database in `/data/nlh.sqlite`.
* `HEALTHCHECK` runs `nlh healthcheck` (a plain HTTP probe of `/healthz` on the address of `NLH_BIND`; a wildcard bind such as the image's `0.0.0.0:8080` is probed through `127.0.0.1`, a bind to one specific IP is probed on that IP), every 10 s with a 10 s start period.
* The root filesystem can be read-only; the only writable path nlh needs is `/data`. `SIGTERM` triggers a graceful shutdown (`STOPSIGNAL`).

Quick start with play chips:

```sh
docker run -d --name nlh -p 8080:8080 -v nlh-data:/data ghcr.io/nlh-rs/nlh:0.41.0
```

## Docker Compose

A hardened service with a config file, a named volume on `/data` and secrets from files:

```yaml
services:
  nlh:
    image: ghcr.io/nlh-rs/nlh:0.41.0
    restart: unless-stopped
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    environment:
      NLH_CONFIG: /etc/nlh/nlh.toml
      NLH_PAYROOF_TOKEN_FILE: /run/secrets/payroof_token
      NLH_PAYROOF_WEBHOOK_SECRET_FILE: /run/secrets/payroof_webhook
      NLH_PAYOUT_PRIVATE_KEY_FILE: /run/secrets/payout_key
      NLH_ADMIN_TOKEN_FILE: /run/secrets/admin_token
    volumes:
      - nlh-data:/data
      - ./nlh.toml:/etc/nlh/nlh.toml:ro
    secrets: [payroof_token, payroof_webhook, payout_key, admin_token]
    ports:
      - "127.0.0.1:8080:8080"
      - "3478:3478/udp"      # voice chat media; only needed with voice on
      - "3478:3478"          # the same over TCP, for players whose network blocks UDP
    healthcheck:
      test: ["CMD", "/usr/local/bin/nlh", "healthcheck"]
      interval: 15s
      timeout: 3s
      retries: 3
      start_period: 10s

volumes:
  nlh-data:

secrets:
  payroof_token: { file: ./secrets/payroof_token }
  payroof_webhook: { file: ./secrets/payroof_webhook }
  payout_key: { file: ./secrets/payout_key }
  admin_token: { file: ./secrets/admin_token }
```

In `nlh.toml` leave `database.path` at its default (`nlh.sqlite`, which resolves to `/data/nlh.sqlite`) or use an absolute path under `/data`. `server.bind` need not be set; `NLH_BIND` from the image wins anyway. Validate before deploying, using the same environment as the service:

```sh
docker compose run --rm --no-deps nlh check-config
```

Use `docker compose up -d`, and `docker compose logs -f nlh` for the logs. Without a payments setup, drop the secrets you do not need and the `[[chains]]`, `[payroof]` and on-chain `[[assets]]` sections.

## Reverse proxy and TLS

nlh speaks plain HTTP only. Terminate TLS in front of it (Caddy, nginx, a cloud load balancer) and expose only the paths you need:

```text
poker.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

* The Payroof webhook (`POST /v1/payroof/webhook`) must be reachable from the Payroof server, over HTTPS.
* Keep `/v1/admin/*` private: restrict it by IP or leave it off the public listener. The admin API is disabled unless `NLH_ADMIN_TOKEN` is set.
* **Rate limits are per client address.** Put the proxy's address in `server.trusted_proxies` (for example `["172.30.53.2/32"]`): for requests from it, the client is the right-most `X-Forwarded-For` entry that is not itself a trusted proxy. The proxy must set or append that header (Caddy and nginx do) and must be the only way in; from any other peer the header is ignored. `GET /healthz` is exempt.
* **WebSockets** (`GET /v1/ws`) need the upgrade to be forwarded. Caddy's `reverse_proxy` does it; for nginx add `proxy_http_version 1.1;`, `proxy_set_header Upgrade $http_upgrade;`, `proxy_set_header Connection "upgrade";` and a `proxy_read_timeout` above `websocket.ping_interval_secs`. Browsers connect with `wss://` and a ticket; see [WebSocket API](../reference/websocket).
* Do not expose the game API without TLS: bearer tokens travel in a header.
* **Agent entry points.** `GET /llms.txt` and `GET /skill.md` describe the room to AI agents, and `POST /mcp` is its MCP server. `GET /prompt`, `GET /{amount}-{SYMBOL}` (`/20-USDC`) and `GET /doordie.md` are the ready task for [`npx doordie`](./ai-agents#long-running-runtime). Set `server.public_url` to the API's public origin so the documents carry absolute links; the task and its player need it. Share these URLs on the API origin so that they work even when the client is on a static host.

* **Game links for agents.** The web client serves `/table/<id>`, `/tournament/<id>` and `/tournament/<id>/table/<n>`; the API answers the same paths with a markdown guide for that game (no secrets, 404 in markdown for an unknown game). So that an agent that is handed such a link and fetches it with `curl` or `wget` gets the guide instead of the single-page app, let the web domain proxy these requests to the API: command-line user agents, and requests that ask for `text/markdown` or `text/plain`, on `/`, `/table/*` and `/tournament/*`. Everything else, browsers included, is served the static files as before:

  ```text
  poker.example.com {
      # The agent documents are always the API's.
      @docs path /llms.txt /skill.md /prompt /doordie.md
      reverse_proxy @docs 127.0.0.1:8080
      @goal path_regexp ^/[0-9]+(\.[0-9]+)?-[^/]+$
      reverse_proxy @goal 127.0.0.1:8080

      # Command-line clients and markdown requests get the guide of the game.
      @cli {
          path / /table/* /tournament/*
          header_regexp User-Agent (?i)^(curl|wget)
      }
      @markdown {
          path / /table/* /tournament/*
          header Accept *text/markdown*
      }
      @plain {
          path / /table/* /tournament/*
          header Accept *text/plain*
      }
      reverse_proxy @cli 127.0.0.1:8080
      reverse_proxy @markdown 127.0.0.1:8080
      reverse_proxy @plain 127.0.0.1:8080

      # The same URL answers differently, so caches must tell the requests apart.
      header +Vary User-Agent
      header +Vary Accept

      # ... then the static web client (root, file_server, try_files for the SPA).
  }
  ```

  Set `server.public_url` so the guide carries absolute links. `GET /` on the API itself returns the room guide. When the browser link has a `#` fragment, share the corresponding **API** game URL (for example `https://api.example.com/tournament/<id>`) with command-line agents; HTTP never sends a fragment to the server.

  **OAuth for MCP clients** needs nothing more than the API origin: the server is its own authorization server, so forward `/.well-known/*`, `/authorize`, `/token`, `/register` and `/revoke` on the API origin. Set `server.public_url` (the HTTPS issuer), `server.web_url` (the consent UI origin) and `server.web_routing` (`"hash"` for standalone clients; `"path"` is the default). Using separate origins is simplest. On a shared origin with path routing, forward OAuth initiation (`/authorize` with `response_type`) to the API, but serve the consent UI for the server's `/authorize?request=…` and `/authorize?error=…` redirects. See [`[oauth]`](./configuration#oauth). Allow a cross-origin consent UI in `server.cors_origins`. Keep the real client address visible with `server.trusted_proxies`: registration and token requests are rate limited per address.

  Hosted MCP connectors (claude.ai) need `https://<api>/mcp` reachable from the internet. `POST /mcp` may hold a request open for up to 50 seconds (`wait_for_turn`), so keep the proxy's read timeout above that (Caddy's default has none; for nginx set `proxy_read_timeout` to at least 60s).

## Voice chat

[Voice and video chat](./voice) turns on as soon as the server knows the address browsers send media to. To switch it on:

1. Set `public_addr = "<public IP>:3478"` under `[voice]` in `nlh.toml`, or the environment variable `NLH_VOICE_PUBLIC_ADDR=<public IP>:3478`. It is the **host's** public IP and the published port (UDP and TCP), not a container address. (`enabled = false` keeps voice off even with an address.)
2. Publish the port over UDP and TCP: `-p 3478:3478/udp -p 3478:3478` (the `ports` line in the Compose file above).
3. Open **UDP and TCP** 3478 in the firewall and in the cloud security group. The reverse proxy does not carry media.
4. Serve the web client over HTTPS: browsers allow the microphone and camera only in a secure context.

Check the log for `voice chat listening (UDP and TCP)`. Voice is limited to play-chip tables unless `voice.real_money` is set; read the [fair-play notes](./voice#fair-play) before changing that.

## Browser client

The [NLH client repository](https://github.com/NLH-rs/NLH-rs.github.io) owns the
browser and native apps. The Rust API does not bundle the UI.

- **Standalone:** open [the browser client](https://nlh-rs.github.io/) and
  enter your API origin, or open a link such as
  `https://nlh-rs.github.io/?server=api.example.com#/tournament/xyz?1`.
  The outer query selects the room; the route query carries invitation `1`.
- **Separate web origin:** publish the standalone hash build on any static
  host, or use `NLH_WEB_MODE=path` and an SPA fallback for clean URLs.
  `NLH_SERVER_URL=https://api.example.com` locks either build to that room;
  otherwise users choose their room.
- **Same origin:** build with `NLH_WEB_MODE=hosted` and split traffic at the
  proxy as shown below. The client always uses the origin that served it.
- **API only:** run [the binary or container](./getting-started#run-it) and
  connect from a native app, a separately hosted browser client, or MCP.

See the [client deployment instructions](https://github.com/NLH-rs/NLH-rs.github.io/blob/main/web/README.md)
for build settings. For a cross-origin browser or native client, allow its
exact origin in `server.cors_origins`. Use HTTPS in production. A hosted room
that only connects to a known API can restrict its web `connect-src` to that
API's HTTPS/WSS origin.

`https://api.example.com/skill.md?1` and `https://api.example.com/mcp?1`
carry the invitation in the HTTP request. They tell the agent how to
attribute a new account; reading either URL alone does not grant credit.
A browser link such as
`https://play.example.com/#/tournament/xyz?1` is instead read by JavaScript;
the client applies it on account creation in the selected room. None of
these links should contain account or agent keys.

### Same-origin example (Caddy)

In the client checkout, run with Node 24 or newer:

```sh
NLH_WEB_MODE=hosted NLH_WEB_ORIGIN=https://poker.example.com/ node web/build.mjs --check
```

Publish `web/dist/` at `/srv/nlh-web` and configure NLH:

```toml
[server]
public_url = "https://poker.example.com"
web_url = "https://poker.example.com"
web_routing = "path"
```

Do not set `NLH_SERVER_URL` for a hosted build. No browser API CORS exception
is needed on the shared origin. Reserve backend routes **before** the SPA
fallback and use `reverse_proxy`, not `handle_path`, so `/v1` stays intact:

```caddy
poker.example.com {
    root * /srv/nlh-web
    @webhook {
        method POST
        path /v1/payroof/webhook
    }
    @private path /v1/admin /v1/admin/* /v1/payroof /v1/payroof/*
    @backend path /v1 /v1/* /mcp /mcp/* /healthz /readyz /llms.txt /skill.md /prompt /doordie.md /.well-known/* /token /register /revoke
    @goal path_regexp ^/[0-9]+(\.[0-9]+)?-[^/]+$
    @oauthStart {
        method GET
        path /authorize
        query response_type=*
    }
    @shareAsset path_regexp ^/(benchmarks\.(png|svg)|hand/[^/]+\.(png|svg|json)|share/(benchmarks|hand/[^/]+))$
    @sharePage path_regexp ^/(benchmarks|hand/[^/.]+)$
    @social {
        method GET HEAD
        path_regexp ^/(benchmarks|hand/[^/.]+)$
        header_regexp User-Agent (?i)(facebookexternalhit|facebot|meta-externalagent|twitterbot|linkedinbot|telegrambot|discordbot|slackbot|whatsapp|applebot|pinterest|mastodon|bluesky|redditbot|skypeuripreview)
    }
    @shared path_regexp ^(/|/table/[^/]+|/tournament/[^/]+(/table/[0-9]+)?)$
    @guide expression `{method}.matches('^(GET|HEAD)$') && ({http.request.header.User-Agent}.matches('(?i)^(curl|wget)') || {http.request.header.Accept}.matches('(?i)text/(markdown|plain)'))`

    route {
        reverse_proxy @webhook 127.0.0.1:8080
        respond @private 404
        reverse_proxy @backend 127.0.0.1:8080
        reverse_proxy @goal 127.0.0.1:8080
        reverse_proxy @oauthStart 127.0.0.1:8080
        reverse_proxy @shareAsset 127.0.0.1:8080
        header @sharePage +Vary User-Agent
        handle @social {
            rewrite * /share{path}
            reverse_proxy 127.0.0.1:8080
        }
        handle @shared {
            header +Vary Accept
            header +Vary User-Agent
            reverse_proxy @guide 127.0.0.1:8080
        }
        @hand path /hand/*
        @table path /table/* /cash/* /tournament/*/table/*
        @tournament path /tournament/*
        rewrite @hand /hand.html
        rewrite @table /table.html
        rewrite @tournament /tournament.html
        try_files {path} /index.html
        file_server
    }
}
```

Keep the original query when rewriting social requests to `/share/benchmarks`
and `/share/hand/<id>`. These routes return Open Graph HTML; browsers still
receive the interactive app at the same public URL. Set `server.public_url`
so image URLs are absolute. When disabling sharing, remove the crawler rewrite
as well so crawlers fall back to the static site metadata.

`/v1/ws` upgrades on the same proxy. `/authorize?response_type=code…` is
OAuth initiation; `/authorize?request=…` and `/authorize?error=…` go to the
client. `/`, `/table/<id>` and `/tournament/<id>` serve HTML to browsers and
Markdown to agents requesting it, including curl and wget. Hash fragments
never reach the server: give command-line agents the API's game URL rather
than a hash link.

When moving an existing deployment, keep the old API host forwarding to the
same server if you still have REST or webhook consumers there. Repoint MCP
clients to the new URL and reconnect OAuth clients: their issuer and protected
resource changed. If the browser origin stays the same, use the client build
setting `NLH_ROOM_STORAGE_ORIGIN` to preserve that room's local account and
preference keys. Do not use it for a different room.

### Search indexing

Path URLs are crawlable, but serving the SPA shell does **not** guarantee user
or tournament pages will be indexed. Some crawlers render JavaScript and some
do not. Hash routes are not separate HTTP resources. For reliable indexing
and rich previews, serve public page content and unique metadata in the
initial HTML (server-rendered or pre-rendered), with canonical path URLs,
internal links or a sitemap, and real `404` responses for missing pages.
Exclude private and personalized data. The client’s generic social cards are
not a substitute for this.

## Backups

The database is a WAL-mode SQLite file; copying the `.sqlite` file while nlh runs is not safe. Take an online backup with SQLite's backup command, from a throwaway container if the host has no `sqlite3`:

```sh
docker run --rm -v nlh-data:/data -v "$PWD/backups:/backups" alpine \
  sh -c 'apk add --no-cache sqlite >/dev/null && sqlite3 /data/nlh.sqlite ".backup /backups/nlh-$(date +%F).sqlite"'
```

Alternatively stop nlh (`docker stop`, which checkpoints the WAL) and copy the volume. Test restores regularly, and restore only while nlh is stopped. The database holds the ledger, signed transactions and the payout nonce counter: losing it loses balances.

## Operations

* Logs go to stdout: filter with `RUST_LOG`, switch to JSON lines with `log_format = "json"`. Tokens and keys are never logged.
* `docker stop` (SIGTERM) shuts down gracefully: in-flight requests are drained for up to `server.request_timeout_secs`, so allow a few seconds of grace.
* Run one instance per database.
* Probe `GET /healthz` (liveness, no dependencies) and `GET /readyz` (database, and the RPC node of every `[[chains]]` entry; `503 not_ready` otherwise).
* Monitor `GET /v1/admin/treasury`: `invariant_ok` must stay `true`, look at `rejected_deposits` (received but uncredited deposits) and the house `revenue`, and watch the hot wallet balances and the `pending` and `signed` withdrawal counts.
* Schema migrations are applied automatically at startup. The 0.41.0 baseline requires a fresh database when coming from older releases; see [Upgrades and migration](./migration#legacy-ledgers).

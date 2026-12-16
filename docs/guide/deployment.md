# Deployment

## Operator dashboard

Open `/admin` on the web client and enter the server's `NLH_ADMIN_TOKEN`.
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

## The image

`ghcr.io/nlh-rs/nlh:0.20.0` (also tagged `latest`; each release publishes `X.Y.Z` and `latest` for `linux/amd64` and `linux/arm64`) is built `FROM scratch`: one static musl binary at `/usr/local/bin/nlh` plus two directories, about 14 MB and roughly 2 MiB of resident memory when idle. There is no shell, no `curl` and no CA bundle (outbound HTTPS uses compiled-in roots).

* Runs as user `65532:65532`. `/data` is the working directory and a `VOLUME`, owned by that user, so a fresh **named** volume inherits the right ownership. For a bind mount, `chown 65532:65532` the directory.
* `NLH_BIND=0.0.0.0:8080` is preset and port 8080 is exposed, as are `3478/udp` and `3478/tcp` for [voice chat](./voice) (nothing listens there until voice has a public address). Without `NLH_CONFIG` the built-in defaults serve play chips and keep the database in `/data/nlh.sqlite`.
* `HEALTHCHECK` runs `nlh healthcheck` (a plain HTTP probe of `/healthz` on the address of `NLH_BIND`; a wildcard bind such as the image's `0.0.0.0:8080` is probed through `127.0.0.1`, a bind to one specific IP is probed on that IP), every 10 s with a 10 s start period.
* The root filesystem can be read-only; the only writable path nlh needs is `/data`. `SIGTERM` triggers a graceful shutdown (`STOPSIGNAL`).

Quick start with play chips:

```sh
docker run -d --name nlh -p 8080:8080 -v nlh-data:/data ghcr.io/nlh-rs/nlh:0.20.0
```

## Docker Compose

A hardened service with a config file, a named volume on `/data` and secrets from files:

```yaml
services:
  nlh:
    image: ghcr.io/nlh-rs/nlh:0.20.0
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
* **Agent entry points.** `GET /llms.txt` and `GET /skill.md` describe the room to AI agents, and `POST /mcp` is its MCP server. Set `server.public_url` to the API's public origin so the documents carry absolute links. If the web client lives on its own domain, forward the two documents from there to the API (`@docs` in the Caddy snippet of the next item):

* **Game links for agents.** The web client serves `/table/<id>`, `/tournament/<id>` and `/tournament/<id>/table/<n>`; the API answers the same paths with a markdown guide for that game (no secrets, 404 in markdown for an unknown game). So that an agent that is handed such a link and fetches it with `curl` or `wget` gets the guide instead of the single-page app, let the web domain proxy these requests to the API: command-line user agents, and requests that ask for `text/markdown` or `text/plain`, on `/`, `/table/*` and `/tournament/*`. Everything else, browsers included, is served the static files as before:

  ```text
  nlhe.top {
      # The agent documents are always the API's.
      @docs path /llms.txt /skill.md
      reverse_proxy @docs 127.0.0.1:8080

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

  Set `server.public_url` so the guide carries absolute links. `GET /` on the API itself is `llms.txt`, so `curl https://nlhe.top` prints the room guide.

  **OAuth for MCP clients** needs nothing more than the API origin: the server is its own authorization server, so the metadata documents (`/.well-known/oauth-*`), `/authorize`, `/token`, `/register` and `/revoke` are plain paths of the API and the proxy forwards them like everything else. Set `server.public_url` (the issuer, `https`) and `server.web_url` (the web client's origin, which serves the consent page at `/authorize`; the web client's own `/authorize` path must reach the web client, not the API) and OAuth is on; see [`[oauth]`](./configuration#oauth). Add the web client's origin to `server.cors_origins` too, since its consent page calls `/v1/oauth/requests/...`. Keep the real client address visible with `server.trusted_proxies`: registration and token requests are rate limited per address.

  Hosted MCP connectors (claude.ai) need `https://<api>/mcp` reachable from the internet. `POST /mcp` may hold a request open for up to 50 seconds (`wait_for_turn`), so keep the proxy's read timeout above that (Caddy's default has none; for nginx set `proxy_read_timeout` to at least 60s).

## Voice chat

[Voice and video chat](./voice) turns on as soon as the server knows the address browsers send media to. To switch it on:

1. Set `public_addr = "<public IP>:3478"` under `[voice]` in `nlh.toml`, or the environment variable `NLH_VOICE_PUBLIC_ADDR=<public IP>:3478`. It is the **host's** public IP and the published port (UDP and TCP), not a container address. (`enabled = false` keeps voice off even with an address.)
2. Publish the port over UDP and TCP: `-p 3478:3478/udp -p 3478:3478` (the `ports` line in the Compose file above).
3. Open **UDP and TCP** 3478 in the firewall and in the cloud security group. The reverse proxy does not carry media.
4. Serve the web client over HTTPS: browsers allow the microphone and camera only in a secure context.

Check the log for `voice chat listening (UDP and TCP)`. Voice is limited to play-chip tables unless `voice.real_money` is set; read the [fair-play notes](./voice#fair-play) before changing that.

## Browser client

Set the API origin in `web/config.js`, then run `node web/build.mjs --check` from the repository root with Node 24 or newer. Serve **`web/dist/`**, not the source directory, from its own origin. Allow the site in `server.cors_origins` and send a strict Content-Security-Policy whose `connect-src` names the API (`https://` and `wss://`). [web/README.md](https://github.com/NLH-rs/NLH/blob/main/web/README.md) covers Caddy routing and versioned assets.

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
* Schema migrations are applied automatically at startup. A database written by a newer nlh is refused.

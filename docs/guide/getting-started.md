# Getting started

nlh is a single static binary. With no configuration it runs with built-in defaults: one play-money asset (`play`, 10,000 chips per new account), no chain and no payments, which is the quickest way to try it.

## Run it

::: code-group
```sh [Docker]
docker run -d --name nlh -p 8080:8080 \
  -v nlh-data:/data \
  ghcr.io/nlh-rs/nlh:0.28.0
```
```sh [cargo install]
cargo install nlh --locked     # Rust 1.95 or newer
nlh                            # defaults, listens on 127.0.0.1:8080
nlh --config nlh.toml          # or with a config file
```
```sh [From source]
git clone https://github.com/NLH-rs/NLH && cd nlh
cargo build --release --locked
./target/release/nlh check-config
./target/release/nlh
```
:::

The image sets `NLH_BIND=0.0.0.0:8080` and stores the database in the `/data` volume (`/data/nlh.sqlite`). Outside Docker, `server.bind` defaults to `127.0.0.1:8080`.

The config path is `--config FILE`, else `NLH_CONFIG`, else `./nlh.toml` if it exists, else the built-in defaults. `nlh check-config` validates a file (and the secrets in the environment) without starting the server. See [Configuration](./configuration).

::: warning
nlh speaks plain HTTP. In production put a TLS reverse proxy in front ([Deployment](./deployment)).
:::

## First requests

Signing up and opening tables or tournaments need a small proof of work (an [Altcha](../reference/api#proof-of-work) challenge, solved in a browser in a fraction of a second; the web client does it for you). For the command line, this helper fetches a challenge and solves it. For local experiments you can instead set `[altcha] enabled = false`.

```sh
proof() { python3 - <<'PY'
import base64, hashlib, json, urllib.request
c = json.load(urllib.request.urlopen("http://localhost:8080/v1/altcha"))
n = next(n for n in range(c["maxnumber"] + 1)
         if hashlib.sha256(f'{c["salt"]}{n}'.encode()).hexdigest() == c["challenge"])
print(base64.b64encode(json.dumps({**c, "number": n}).encode()).decode())
PY
}
```

```sh
curl -s localhost:8080/healthz
# {"status":"ok"}

# Create an account. The token is shown ONCE; store it.
curl -s -X POST localhost:8080/v1/accounts -H "altcha: $(proof)" \
  -H 'content-type: application/json' -d '{"name":"alice"}'
# {"id":"…","name":"alice","token":"nlh_…"}

export TOKEN=nlh_...
curl -s localhost:8080/v1/me -H "authorization: Bearer $TOKEN"
# {"id":"…","name":"alice","balances":{"play":10000},"payout_address":null,"auto_withdraw":false,"created_at":…}
```

Sit down at a random table. The built-in defaults keep one lobby preset open, `Play 6-max 5/10`, so quick-seat works straight away:

```sh
curl -s -X POST localhost:8080/v1/tables/seat \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"preset":"Play 6-max 5/10","buy_in":500}'
# the answer is the table you were seated at; note its "id"
```

You can also open your own table (any account may) and join it directly:

```sh
curl -s -X POST localhost:8080/v1/tables -H "altcha: $(proof)" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"name":"Friends","asset":"play","seats":6,"small_blind":1,"big_blind":2,"min_buy_in":40,"max_buy_in":200}'
```

The server deals automatically once two funded players are seated. Fetch the table (the `revision` and, when it is your turn, `hand.legal`) and act:

```sh
curl -s localhost:8080/v1/tables/$TABLE -H "authorization: Bearer $TOKEN"

curl -s -X POST localhost:8080/v1/tables/$TABLE/actions \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"revision":7,"action":{"type":"call"}}'
```

Always send the `revision` from your latest view; a stale one returns `409 stale_revision`. Lobby presets (tables the server keeps open for quick-seat) are configured in `[[lobby.cash]]`. The full list of routes, bodies and errors is in the [HTTP API](../reference/api).

## Next steps

* Enable native-coin and ERC-20 bankrolls: [Payments](./payments).
* Understand table and tournament rules: [Games](./games).
* Lobby presets, limits and timeouts: [Configuration](./configuration).
* Run it for real: [Deployment](./deployment).

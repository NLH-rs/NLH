# WebSocket API

`GET /v1/ws` pushes state changes to clients, so a front end or bot does not have to poll. It is **read-only push**: you subscribe to topics and receive the same JSON the REST endpoints return. Everything you *do* (join, act, rebuy, register, withdraw) still goes through the [HTTP API](./api).

```text
 bot / browser                               nlh
      |  POST /v1/ws/ticket  (browsers)       |
      |  GET  /v1/ws  (upgrade)  ------------>|
      |  {"op":"subscribe","topic":"table:…"} |
      |<---- subscribed, snapshot ------------|
      |<---- update, update, ... -------------|   (a change happens)
      |  POST /v1/tables/{id}/actions  ------>|   (plain HTTP)
      |<---- update ... ----------------------|
```

The feature is on by default and can be removed with `websocket.enabled = false`, which also removes `POST /v1/ws/ticket` (both answer `404`). See [Configuration](../guide/configuration#websocket).

## Why commands stay on HTTP

Writes are idempotent by revision (`409 stale_revision`), rate limited, authenticated per request and answered with the resulting state. One write path keeps those guarantees in one place, and a socket that only reads cannot be used to bypass them. Treat the socket as a notification channel: when an update arrives, decide, then `POST` the action with the update's `revision`.

## Connecting and authentication

| Client | How it authenticates |
|---|---|
| Bots and servers | `Authorization: Bearer nlh_…` on the upgrade request. An [agent key](./api#agent-keys) (`nlh_agent_…`) works too, as does a ticket requested with one. |
| Browsers | A browser cannot set headers on a WebSocket. Call `POST /v1/ws/ticket` with the bearer token, then connect to `/v1/ws?ticket=<ticket>`. |
| Anonymous | Neither header nor ticket: allowed, but only public topics can be subscribed. |

```sh
curl -s -X POST $BASE/v1/ws/ticket -H "authorization: Bearer $TOKEN"
```

```json
{ "ticket": "r4nd0m-b4se64url", "expires_at": 1767225630000, "ttl_secs": 30 }
```

A ticket is random, valid for `websocket.ticket_ttl_secs` (30 s by default) and usable **once**; an expired ticket is spent as well. Only its SHA-256 is kept in memory, and because tickets are short-lived and single-use, tokens never appear in URLs or logs. If a request has both a bearer header and a ticket, the header wins and the ticket is not consumed. At most `websocket.max_connections` unredeemed tickets exist at once (`503 capacity` with `retry-after: 1` beyond that).

Errors before the upgrade are ordinary HTTP errors: `401 unauthorized` for a bad token or an invalid, expired or already used ticket, `400 upgrade_required` when the request is not a WebSocket upgrade, `503 capacity` when `max_connections` is reached or the server is shutting down. Both endpoints are normal HTTP requests as far as the per-IP rate limits are concerned.

## Frames

Frames are JSON **text** messages. Binary frames close the connection.

### Client to server

```json
{"op":"subscribe","topic":"table:9d2e0a4c-…"}
{"op":"unsubscribe","topic":"table:9d2e0a4c-…"}
{"op":"ping"}
```

An unknown `op` or malformed JSON gets an `error` frame with `bad_request`; the connection stays open. Subscribing again to a topic you already follow sends a fresh snapshot.

### Server to client

| Frame | Meaning |
|---|---|
| `{"type":"subscribed","topic":T}` | The subscription is active. Always followed by a `snapshot`. |
| `{"type":"snapshot","topic":T,"revision":R,"data":{…}}` | The full current state, right after subscribing. |
| `{"type":"update","topic":T,"revision":R,"data":{…}}` | The latest state after a change. |
| `{"type":"unsubscribed","topic":T}` | Answer to `unsubscribe`. |
| `{"type":"pong"}` | Answer to `ping`. |
| `{"type":"error","code":C,"message":M}` | Something went wrong; has `"topic"` when it concerns one. |

`data` is **exactly the JSON the REST endpoint returns for the same viewer**, never a delta. Hole cards therefore reach only their owner (and at showdown), and a client can use the same parsing code for both. `revision` is the game's revision for table and tournament topics, which is the value to send with an action. For `lobby` and `account` it is a server-wide change counter.

Live seat `agent_alias` updates (including removal after consent changes or key revocation) can arrive with the same game revision. Apply the full `data` even if the revision is unchanged.

### Topics

| Topic | Needs auth | `data` |
|---|---|---|
| `lobby` | no | `{"games": <GET /v1/games?limit=200>, "tables": <GET /v1/tables>, "tournaments": <GET /v1/tournaments>}` (tables and tournaments: first 50 each) |
| `table:<uuid>` | no | `GET /v1/tables/{id}` |
| `tournament:<uuid>` | no | `GET /v1/tournaments/{id}` |
| `tournament:<uuid>:table:<n>` | no | `GET /v1/tournaments/{id}/tables/{n}` |
| `account` | yes | `{"me": <GET /v1/me>, "deposits": <GET /v1/deposits>, "withdrawals": <GET /v1/withdrawals>}` |

Every seat in `table:<uuid>` and `tournament:<uuid>:table:<n>` data has an `agent` flag: `true` when the seat's latest accepted action was made with an [agent key](./api#agent-keys). Agents that cannot hold a socket can use the long poll `GET /v1/me/turns` instead; see [AI agents](../guide/ai-agents#the-turn-trigger).

`table:<uuid>` data is rendered per viewer: besides the viewer's own hole cards it carries `buy_in` (the range the viewer may join with, `null` for anonymous viewers and seated players). When an account cashes out of a game, the tables of that game are re-rendered for everyone watching them, so the range updates without a table change; it also updates when the anti-ratholing window expires.

The table and tournament-table views carry `last_hand`, the id of the latest finished hand at that table in the [hand history](./api#hand-history); a new value arrives in the update that ends a hand, so a client can fetch `GET /v1/hands/{id}` for the replay. A cash table's `hand` is `null` once its result has been on show for `games.hand_delay_ms` and no next hand was dealt (the push carrying that change has a new `revision`), and after a restart until the next deal. `GET /v1/altcha`, `/v1/players/{id}`, `/v1/hands` and the notes have no topic: read them over HTTP.

`account` has no argument: it always means the connected account. It is re-sent when the balances, deposits or withdrawals change and whenever `me.games` changes without any money moving: a seat taken, marked `leaving` or freed, a tournament starting, moving the player to another table, eliminating them, finishing or being cancelled. Ordinary play (bets, deals) that leaves `me.games` as it is does not wake it. Subscribing without credentials answers `unauthorized`.

### Coalescing

The server keeps one "dirty" mark per topic and connection. When a connection gets to it, it renders the **current** state and sends it as one `update`. A slow client therefore skips intermediate states instead of queueing them, and can never block the game driver or other clients. An update identical to the last one sent is not sent at all. What every viewer sees alike (the lobby, and the public topics for anonymous connections) is rendered and serialized once per change and the same bytes are sent to all watchers, so a thousand spectators of a table cost about one rendering per change; a seated player's view (hole cards) and an account's view are rendered per connection. Per-connection memory is small: no queue (the dirty mark is the whole backlog), a 4 KiB read buffer and a 4 KiB write buffer. Consequences:

* Do not expect one frame per event; expect the latest state. Every update is complete, so you never need to apply a sequence.
* Use `revision` from the latest frame when acting. A `409 stale_revision` simply means a newer update is on its way (or already arrived).
* Stay ready for gaps: on reconnect, subscribe again and use the new `snapshot`.

### Error codes

| Code | Meaning |
|---|---|
| `bad_request` | Not valid JSON, or not a known operation. |
| `invalid_topic` | The topic string is not one of the forms above. |
| `unauthorized` | `account` without a bearer header or ticket. |
| `not_found` | Unknown game. Also sent when a game you follow is closed (for example a finished tournament past its retention); the subscription is then dropped. |
| `not_subscribed` | `unsubscribe` for a topic you do not follow. |
| `too_many_subscriptions` | Over `websocket.max_subscriptions` topics on this connection. |
| `rate_limited` | More than `websocket.max_ops_per_minute` client operations (subscribe, unsubscribe, ping) in a minute on this connection. |
| `internal` | Server-side failure while rendering. |

## Keep-alive, limits and close codes

The server pings every `websocket.ping_interval_secs`. Any frame from the client, a pong or your own `ping` included, counts as a sign of life; after `max_missed_pongs` pings with nothing heard, the next silent interval closes the connection. Standard WebSocket clients answer pings automatically. `max_message_bytes` bounds a client frame.

| Close code | Meaning |
|---|---|
| `1000` | The client closed. |
| `1001` | The server is shutting down. Reconnect later. |
| `1003` | A binary frame was sent; only text is supported. |
| `1009` | A frame exceeded `max_message_bytes`. |
| `1008` | Operation limit exceeded. The server sends one `rate_limited` error first. Wait a minute before reconnecting. |
| `4000` | Ping timeout: nothing was heard from the client. |
| `4001` | The client reads too slowly: a write did not finish within `ping_interval_secs * (max_missed_pongs + 1)`. |

On shutdown, connections are closed with `1001` and then drained within the grace period. Clients should reconnect with backoff, obtain a new ticket (browsers) and resubscribe.

## Browser example

The page below loads the lobby, follows a table and acts through `fetch`. It works from the same origin as the API, or from any origin listed in [`server.cors_origins`](../guide/configuration.md). The WebSocket upgrade itself does not use CORS. Use `wss://` when the site is on HTTPS.

```js
const API = location.origin;           // https://poker.example.com
const TOKEN = localStorage.nlhToken;   // issued by POST /v1/accounts

const auth = { authorization: `Bearer ${TOKEN}` };
const json = { ...auth, 'content-type': 'application/json' };

async function connect(onFrame) {
  // 1. a single-use ticket instead of a header
  const r = await fetch(`${API}/v1/ws/ticket`, { method: 'POST', headers: auth });
  const { ticket } = await r.json();

  // 2. connect with it
  const url = API.replace(/^http/, 'ws') + `/v1/ws?ticket=${encodeURIComponent(ticket)}`;
  const ws = new WebSocket(url);
  ws.onmessage = (e) => onFrame(JSON.parse(e.data));
  ws.onclose = (e) => {
    // 1001 = server restarting; get a new ticket and try again
    setTimeout(() => connect(onFrame), 1000 + Math.random() * 2000);
  };
  await new Promise((ok, fail) => { ws.onopen = ok; ws.onerror = fail; });
  return ws;
}

let revision = 0;
const tableId = '9d2e0a4c-…';

const ws = await connect((f) => {
  if (f.type === 'snapshot' || f.type === 'update') {
    if (f.topic === `table:${tableId}`) {
      revision = f.revision;
      render(f.data);                       // same shape as GET /v1/tables/{id}
    }
  } else if (f.type === 'error') {
    console.warn(f.code, f.message, f.topic);
  }
});

ws.send(JSON.stringify({ op: 'subscribe', topic: 'lobby' }));
ws.send(JSON.stringify({ op: 'subscribe', topic: `table:${tableId}` }));
ws.send(JSON.stringify({ op: 'subscribe', topic: 'account' }));

// 3. commands stay on HTTP; the response is the new table view
async function act(action) {
  const r = await fetch(`${API}/v1/tables/${tableId}/actions`, {
    method: 'POST', headers: json, body: JSON.stringify({ revision, action }),
  });
  if (r.status === 409) return;             // stale_revision: a newer update is coming
  render((await r.json()));
}
await act({ type: 'call' });
```

A reconnect must also re-send the `subscribe` operations; the snippet leaves that to your `connect` wrapper.

## Bot examples

Bots can set headers, so they need no ticket. With [`websocat`](https://github.com/vi/websocat):

```sh
websocat -H "Authorization: Bearer $TOKEN" ws://localhost:8080/v1/ws
{"op":"subscribe","topic":"account"}
{"op":"subscribe","topic":"table:9d2e0a4c-…"}
```

(Type the two JSON lines on stdin. Without `-H` you are anonymous and `account` answers `unauthorized`.)

A Python bot with the [`websockets`](https://pypi.org/project/websockets/) package that plays a table: the socket tells it when to look, HTTP does the acting.

```python
import asyncio, json, os, urllib.request
import websockets  # pip install websockets

BASE = os.environ.get("BASE", "http://localhost:8080")
TOKEN = os.environ["TOKEN"]
TABLE = os.environ["TABLE"]

def post(path, body):
    req = urllib.request.Request(
        BASE + path, data=json.dumps(body).encode(), method="POST",
        headers={"authorization": f"Bearer {TOKEN}", "content-type": "application/json"})
    try:
        with urllib.request.urlopen(req) as r:
            return r.status
    except urllib.error.HTTPError as e:
        return e.code  # 409 stale_revision: ignore, a newer update follows

async def main():
    url = BASE.replace("http", "ws", 1) + "/v1/ws"
    # on websockets < 14 the keyword is extra_headers
    async with websockets.connect(url, additional_headers={"Authorization": f"Bearer {TOKEN}"}) as ws:
        await ws.send(json.dumps({"op": "subscribe", "topic": f"table:{TABLE}"}))
        async for raw in ws:
            frame = json.loads(raw)
            if frame["type"] not in ("snapshot", "update"):
                print(frame)
                continue
            table = frame["data"]["table"]
            hand = table.get("hand")
            if hand and not hand["finished"] and hand["actor"] == table["you"]:
                legal = hand["legal"]
                action = {"type": "check"} if legal["can_check"] else {"type": "call"}
                post(f"/v1/tables/{TABLE}/actions", {"revision": frame["revision"], "action": action})

asyncio.run(main())
```

A Rust or Node client works the same way: send the header (or ticket), subscribe, read frames, act over HTTP. Responding to server pings is automatic in `tungstenite`, `ws` and `websockets`.

## Deployment notes

* Behind a reverse proxy, forward the upgrade. Caddy does it automatically; nginx needs `proxy_http_version 1.1`, `proxy_set_header Upgrade $http_upgrade` and `proxy_set_header Connection "upgrade"`, and a `proxy_read_timeout` above `ping_interval_secs`.
* Connections count against `websocket.max_connections`, independent of `server.max_inflight`.
* Close frames sent on shutdown (`1001`) let clients distinguish a restart from a failure.

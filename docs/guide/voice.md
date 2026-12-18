# Voice and video chat

Players seated at a table can talk to each other and show a camera, in the browser, without any other app. It turns on once the server knows its public address (`voice.public_addr` or `NLH_VOICE_PUBLIC_ADDR`). This page explains how it works, how to switch it on and what can go wrong.

## How it works

Each table is a **room**: a cash table, or one table of a tournament. The server runs a small WebRTC relay (an SFU, built on [str0m](https://github.com/algesten/str0m)) in the same process as the poker server. A player's browser sends its microphone and camera **once** to the server, and the server forwards the packets to the other players of the room. It does not decode, mix or transcode them.

* **One UDP socket** carries the media of every player (`voice.udp_bind`, port 3478 by default). The same port is also open over **TCP** (ICE-TCP, [RFC 6544](https://www.rfc-editor.org/rfc/rfc6544), packets framed as in [RFC 4571](https://www.rfc-editor.org/rfc/rfc4571)) for players whose network blocks UDP. Browsers prefer UDP and fall back to TCP by themselves; TCP adds latency when packets are lost, so it is a fallback, not the main path.
* **ICE-lite.** The server has exactly one address to offer, `voice.public_addr`, over UDP and (with `voice.tcp`) over TCP. Browsers connect to it directly.
* **Opus and VP8 only.** Every browser (Chrome, Firefox, Safari) supports both, so the relay never needs to convert between them. There is no simulcast.
* **No TURN.** A browser that can reach neither the UDP nor the TCP port of the server's address cannot take part (the game itself still works). See [Troubleshooting](#troubleshooting).

```text
 browser A ──┐                                    ┌── browser B
             │  HTTPS: POST /v1/tables/{id}/voice │
             ├──────────────► nlh (API) ◄─────────┤   first offer and answer
             │                                    │
             └─ UDP :3478 (or TCP) ► nlh (SFU) ◄──┘   media, and the data channel "nlh"
```

### Signalling

1. **First offer, over HTTP.** The browser creates a WebRTC connection with an audio and a video transceiver and a data channel named `nlh`. It sends its SDP offer with `POST /v1/tables/{id}/voice` (or `POST /v1/tournaments/{id}/tables/{table}/voice`). The response holds the server's SDP answer. See the [API](../reference/api#voice).
2. **Later, over the data channel.** After that the server is the **only** offerer, so the two sides never offer at once. When a player joins, leaves or turns a device on, the server adds or removes one send-only track per remote source and sends an `offer` on the channel. The browser replies with an `answer`.

The data channel carries JSON text messages. Messages from the server:

```json
{ "type": "offer", "sdp": "v=0\r\n…" }
{ "type": "peers", "peers": [
    { "player": "6f1c0f0e-…", "mic": true, "cam": false,
      "tracks": [ { "mid": "3", "kind": "audio" } ] } ] }
{ "type": "bye", "reason": "not_seated" }
```

| Message | Meaning |
|---|---|
| `offer` | A renegotiation. Answer it with `answer`. A client that does not answer within 20 s is dropped. |
| `peers` | The other players of the room: their account `player` id, whether `mic` and `cam` are on, and the `tracks` they send to you. `mid` is the media id of the track on your connection, `kind` is `audio` or `video`. Sent whenever it changes. |
| `bye` | The server ends your session. `reason` is `not_seated` (you left the table or were eliminated), `replaced` (you joined the same room again) or `shutdown` (the server is stopping). |

Messages from the browser:

```json
{ "type": "answer", "sdp": "v=0\r\n…" }
{ "type": "state", "mic": true, "cam": false }
{ "type": "video", "enabled": false }
```

`video` says whether the browser wants to receive the others' video at all (default yes). A client that hides the video tiles, or sits in a background tab, sends `enabled: false` and the server stops forwarding video to it, which saves the most bandwidth and CPU on the relay; `enabled: true` resumes it with fresh keyframes. Audio is unaffected. `answer` replies to an `offer`. `state` says whether the microphone and camera are on; the server passes it on to the others in `peers`. Unknown messages and binary messages are ignored. A message larger than 64 KiB closes the session. The browser client is [`web/js/rtc/voice.js`](https://github.com/NLH-rs/NLH-rs.github.io/blob/main/web/js/rtc/voice.js).

### Who may join

* **Only players seated at the table**: a cash seat, or a player still alive at that tournament table. Others get `403 not_seated`. Spectators cannot listen.
* **Re-check every 2 seconds.** The server checks the seats of everyone in a room. A player who left, or was eliminated, or moved to another tournament table gets `bye` with `not_seated`. The web client then joins the new table's room.
* **One connection per player and room.** A new join of the same player replaces the old one, which gets `bye` with `replaced`. Two browser tabs of one player therefore do not both stay connected.
* **A connection that does not complete ICE within 20 s is dropped.**
* These endpoints need the account token. An [agent key](./ai-agents#agent-keys) gets `403 agent_key_forbidden`: the agent plays, the people talk, and a leaked key cannot listen in.

## Privacy

* **Joining only listens.** The browser asks for the microphone or the camera **only when the player turns it on**, never before. Turning it off releases the device (the camera light goes out). The table bar shows three toggles: headphones (join and listen), microphone and camera. On phones only the headphones show until the player joins, then all three. A spectator sees the headphones dimmed, with a hint to take a seat. Once joined, a badge on the headphones counts the other players in the chat, and a player who is alone there is told so: the others hear you only after they join too.
* **The speaking light** on a player's plate is measured in the browser from the audio. It needs no extra request.
* **Media is encrypted in transit** (DTLS-SRTP) between each browser and the server. It is **not end-to-end**: the server relays the packets and could, in principle, see them. nlh has no recording feature and stores no media.
* Players learn each other's account ids from `peers`, which they already see at the table.

## Fair play

Talking at a table enables collusion: players can share their cards and plans. For that reason voice works **only at play-chip tables** unless the operator sets `voice.real_money = true`. At a real-money table without it, the join is `403 voice_not_allowed`, and `GET /v1/room` says so, so a client can hide the controls.

Leave it off for real money unless you accept that risk. Voice is also not a way around the other [fair-play](./games#fair-play) rules: one seat per account, the table limit and the address rule apply as before.

## Configuration

```toml
[voice]
udp_bind = "0.0.0.0:3478"
tcp = true
public_addr = "203.0.113.7:3478"   # setting it turns voice on
real_money = false
max_peers = 100
max_video_kbps = 400
```

| Key | Default | Description |
|---|---|---|
| `enabled` | unset | Unset: voice is on when `public_addr` is set. `false` keeps it off; `true` makes a missing `public_addr` an error. When off, the endpoints are plain `404` and no socket is opened. |
| `udp_bind` | `"0.0.0.0:3478"` | The local UDP socket (an IP literal and a port). The server does not start if it cannot bind it. |
| `tcp` | `true` | Also accept ICE-TCP on the same address and port as `udp_bind` (TCP `3478` by default) and advertise it as a second, lower-priority candidate. The server does not start if it cannot bind it. Set `false` if you cannot publish the TCP port. At most `2 x max_peers` TCP connections (16 per client IP) are served; a connection that carries no valid ICE packet within 20 s, or is silent for 30 s, is closed. |
| `public_addr` | none | **Turns voice on.** The environment variable `NLH_VOICE_PUBLIC_ADDR` overrides it. The address browsers send media to: your server's **public IP** and the **published port** (UDP, and TCP when `tcp` is on), as `IP:port`. It must be an IP address, not a host name, and not `0.0.0.0` or port `0`. |
| `real_money` | `false` | Allow voice at tables of non-play assets. |
| `max_peers` | `100` | Simultaneous connections across all rooms, `1..=5000`. More joins get `503 voice_full`. Every video stream is relayed to up to eight others, so size it for the host. |
| `max_video_kbps` | `400` | Ceiling for the video each browser sends (`b=AS` in the SDP answer), `0..=8000`; `0` leaves it to the browser. |

These keys are only checked while voice is on. Without an address the log says `voice chat off: set voice.public_addr`. `nlh check-config` reports a missing or unusable `public_addr`. See [Configuration](./configuration#voice).

`GET /v1/room` has a `voice` object, `{"enabled": true, "real_money": false}`, which the web client reads to show or hide the controls.

## Deployment

The API goes through your HTTPS proxy as before. The **media does not**: it goes straight from the browser to the server over UDP (or the TCP fallback), so the proxy cannot carry it.

### Docker

Publish the UDP and the TCP port and tell nlh the host's public address. The image already exposes `3478/udp` and `3478/tcp`:

```yaml
services:
  nlh:
    image: ghcr.io/nlh-rs/nlh:0.28.0
    ports:
      - "127.0.0.1:8080:8080"
      - "3478:3478/udp"
      - "3478:3478"
```

With `docker run`: `-p 3478:3478/udp -p 3478:3478`. In `nlh.toml`:

```toml
[voice]
public_addr = "203.0.113.7:3478"   # the host's public IP and the published port
```

or, without touching the file, `NLH_VOICE_PUBLIC_ADDR=203.0.113.7:3478` in the container's environment.

`public_addr` is the **host's** public IP, never the container's. If you publish a different port (`-p 40000:3478/udp -p 40000:3478`), use that port in `public_addr` and leave `udp_bind` alone. UDP and TCP must use the same port number.

### Firewall and NAT

Allow inbound **UDP and TCP** on that port, in the host firewall and in any cloud security group (for example `ufw allow 3478/udp` and `ufw allow 3478/tcp`). Without the TCP rule voice still works for everyone whose network passes UDP; players behind a UDP-blocking network or VPN cannot connect. Behind a NAT router, forward both to the server and use the router's public IP in `public_addr`. A CDN or HTTP proxy (such as Cloudflare's proxy) does not carry this traffic: use the server's real address.

### HTTPS

Browsers allow the microphone and camera only on a **secure context**: HTTPS, or `localhost` while testing. Serve the web client over HTTPS (see the Caddy example in [Deployment](./deployment#reverse-proxy-and-tls)). Do not send a `Permissions-Policy` header that disables `microphone` or `camera`. WebRTC media is not governed by the `connect-src` of a Content-Security-Policy; the signalling request goes to the API origin, which is already listed.

The API origin must be reachable from the web client with CORS ([`server.cors_origins`](./configuration#server)).

### Start-up check

The log says `voice chat listening (UDP and TCP)` with the `bind` and `public` addresses when the relay is up. `voice: unusable public_addr` in the log means the address could not be used as a candidate.

## Limits

| Limit | Value |
|---|---|
| Players per room | One per seat (at most 9) |
| Peers on the server | `voice.max_peers` (default 100, at most 5000) |
| Codecs | Opus (audio), VP8 (video) |
| Media sections in an offer | 1 to 8; the offer is at most 64 KiB |
| Tracks one player sends | At most 4 |
| Data channel message | At most 64 KiB |
| Seat re-check | Every 2 s |

The web client sends video at about 320x240, 15 fps and 300 kbit/s.

Restarting the server ends every session (`bye` with `shutdown`). The web client reconnects by itself a few times.

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| No voice controls in the web client | Voice is off (no `public_addr`, or `enabled = false`); the page is not on HTTPS; the table is real-money and `real_money` is `false`; or the browser has no WebRTC. Check `GET /v1/room`. A spectator sees only dimmed headphones: take a seat. |
| I turned my camera on but the others do not see or hear me | They have not joined the chat. Each player taps the headphones first; the badge on yours counts who is in. |
| The console reports `connect-src` blocking a `data:` URL (or similar CSP errors) | Harmless. A browser extension injects the script; the voice client makes no `data:` requests and media is not subject to `connect-src`. Ignore it, or use a private window without extensions. |
| `404` on `POST /v1/tables/{id}/voice` | Voice is disabled, or the table does not exist. |
| `403 not_seated` | The caller does not sit at that table (or is not alive at that tournament table). |
| `403 voice_not_allowed` | A real-money table and `real_money = false`. |
| `422 invalid_sdp` | The offer is unusable, has no media section, or has more than 8. |
| `503 voice_full` | `max_peers` or the room is full. `retry-after: 30`. |
| `503 voice_unavailable` | The relay is not running or answered too slowly. `retry-after: 5`. |
| The join works, but there is no sound and the session ends after about 20 s | Neither UDP nor TCP reaches the server: the ports are not published or open, or `public_addr` is wrong. Test from outside, from the same network as the player. |
| The web client says it "can't reach the voice server from this network" | The browser never connected: a VPN or firewall blocks both UDP and TCP to `public_addr`, or the port is closed on the server. The game is unaffected. Publish and open **both** `3478/udp` and `3478/tcp` (TCP only helps where UDP is blocked), then try another network or turn the VPN off. |
| It works on one network, not on another | The player's network blocks UDP (some offices, guest Wi-Fi, VPNs). They connect over TCP when `tcp = true` and the TCP port is open; otherwise there is no fallback (no TURN). |
| The browser blocks the microphone | Not a secure context, or the site's permission is blocked, or another app holds the device. The page shows a message for each case. |

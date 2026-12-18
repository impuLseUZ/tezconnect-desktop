# Network design

Stage 3 implements sessions between two Tez Connect instances on one LAN: discovery by Remote ID, TCP signaling,
an approval step on the host, and a WebRTC video stream from host to viewer. Remote control runs on the `input` data
channel (stage 4, [INPUT.md](INPUT.md)); the verification code, rate limiting and a separate approval window come in
stage 5.

## LAN availability

`network::status` enumerates interfaces every 3 s (`if-addrs`). The device is **Online** when at least one
non-loopback, non-link-local IPv4 address exists. Changes are emitted to the UI as `network://status`.
The listener state (port, discoverable) is part of the device overview (`lan`) and shown in Settings → Network.

## Discovery (`signaling::discovery`)

- Each instance advertises `<remote id>._nexdesk._tcp.local.` with crate `mdns-sd` (pure Rust, IPv4 only),
  TXT records `id=<9 digits>`, `name=<computer name>`, `v=<protocol version>`, and its signaling port.
  The advertisement is refreshed when the computer name changes and withdrawn on exit.
- Connecting by ID browses the service type for up to 4 s and takes the first answer whose `id` matches.
- Fallback: connect by IPv4 address (`192.168.1.20` or `192.168.1.20:47801`) — "Use IP address" on Home.
- Not implemented yet: warning when another device on the LAN advertises the same ID (ROADMAP).

## Signaling transport (`signaling`)

- The session layer only sees a `SignalingChannel` — typed send/receive queues. The LAN implementation
  (`lan_tcp`) is TCP with frames of a 4-byte big-endian length plus UTF-8 JSON, at most 64 KiB per frame.
  A malformed or oversized frame closes the connection. A future WebSocket transport to the Tez Connect Signaling
  Server produces the same channel; `session` and `webrtc` do not change.
- Listener: `0.0.0.0:<lanPort>` (default **47800**, Settings → Network, applies after restart). If the port is
  taken, the next 9 ports are tried and the one in use is advertised — so two profiles on one PC work.
- Protocol version 1. Messages (`type` tag, camelCase fields):

| Message | Direction | Fields |
|---|---|---|
| `hello` | viewer → host | `protocol`, `remoteId` (viewer), `name`, `targetId` (ID the viewer meant, `null` for IP), `appVersion` |
| `accept` | host → viewer | `remoteId`, `name` (host) |
| `reject` | host → viewer | `reason`: `declined`, `timeout`, `busy`, `wrongId`, `incompatible`, `badRequest` |
| `offer` / `answer` | host → viewer / viewer → host | `sdp` |
| `bye` | either | `reason`: `ended`, `error` |

There is no message that runs commands, opens files or carries input yet; unknown types close the connection.

### Sequence

```
Viewer (WebView2 + Rust)                    Host (Rust)
  │ mDNS: who is 839245761? ───────────────►│ (answer: 192.168.1.5:47800)
  │── TCP connect ─────────────────────────►│
  │── hello{remoteId,name,targetId} ───────►│  checks version and targetId; busy → reject
  │                                          │  approval dialog (ID, name, IP), 30 s, Decline focused
  │◄────────────────────────── accept/reject │  nothing is captured before accept
  │◄────────────────────────────── offer(sdp)│  str0m peer: H.264 sendonly + "input" data channel,
  │  WebView answers, waits for ICE gathering │  host candidates of every LAN IPv4 address
  │── answer(sdp) ─────────────────────────►│
  │════ ICE → DTLS-SRTP media + SCTP data ═══│  on "connected": capture + encoding start
  │── bye ─────────────────────────────────►│  either side; host banner always has End session
```

Timeouts: hello 10 s · approval 30 s (viewer waits 40 s) · offer 20 s · answer 15–20 s · media connection 20–25 s ·
lost ICE path 10 s grace on the host, 8 s in the viewer. The signaling TCP connection stays open for the whole
session; if it breaks, the session ends as *connection lost*.

## WebRTC

**Host — `webrtc::host::HostPeer` on [str0m](https://github.com/algesten/str0m) 0.26** (sans-I/O):
DTLS-SRTP (crypto backend: Windows CNG, no C toolchain needed), full ICE agent, H.264 packetization
(Annex-B in, STAP-A/FU-A out), NACK + RTX, TWCC feedback with GCC bandwidth estimation and a leaky-bucket pacer.
The plan named webrtc-rs 0.21 first and str0m as the fallback. str0m was chosen up front because webrtc-rs 0.21
is a fresh rewrite (an async wrapper over a new sans-I/O core), while str0m is used in production and already has
the BWE, pacer and Windows crypto backend that stage 3 needs.

Implementation notes:
- One UDP socket per LAN IPv4 address (str0m must know the local address a packet arrived on); one host candidate
  each. Loopback is not offered (Chromium does not pair with it); two instances on one PC use the LAN address.
- Chromium hides its own host candidates behind random `*.local` mDNS names. The viewer removes those lines from
  the answer; the host learns the viewer's real address from its ICE checks (peer-reflexive candidates).
- The pacer asks for an immediate timeout after every packet. Due timeouts are fed straight back into the engine
  instead of waiting for an OS timer — on Windows that wait costs several milliseconds per packet and capped the
  stream at ~0.6 Mbit/s before the fix.
- Windows reports an earlier ICMP "port unreachable" as a receive error (`WSAECONNRESET`); the reader ignores it.
- SDP offers H.264 Constrained Baseline `profile-level-id=42e01f;packetization-mode=1;level-asymmetry-allowed=1`
  (PT 108, RTX 109). The encoder may use a higher level for large screens (level asymmetry).

**Bandwidth adaptation (`webrtc::bitrate`)**: GCC estimates the available bitrate from TWCC feedback. The encoder
gets 85 % of the estimate, between 0.5 Mbit/s and a quality ceiling (the *Prefer quality* bits-per-pixel model for
`Automatic`, otherwise the chosen preset). Decreases apply at once; increases at most once per second and only if
≥ 10 %. A still desktop sends almost nothing, which would let the estimate sink; the host pads up to
min(ceiling / 2, 2 Mbit/s) so the next burst of activity starts sharp (Chrome does the same for screen sharing).
Keyframe requests (PLI/FIR) from the viewer force an IDR frame.

**Viewer — WebView2 `RTCPeerConnection`** (`src/lib/viewerPeer.ts`, owned by `src/lib/viewerConnection.ts`):
no STUN/TURN servers, `jitterBufferTarget = 0` for lowest latency, hardware H.264 decoding by Chromium, frames
never cross IPC. It reports `connected`/`failed` to Rust (`report_viewer_state`) and reads `getStats()` every
second (FPS, resolution, bitrate, round trip, loss, jitter-buffer delay, decoder).

## Tez Connect server (`server`)

The device keeps one connection to the Tez Connect server (production `https://go.tezconnect.uz:3477`,
Settings → Connection → *Server address*). The server's own docs (`go.tezconnect.uz/docs`:
`DESKTOP_CLIENT_HANDOFF.md`, `CLIENT_INTEGRATION.md`, `SIGNALING_PROTOCOL.md`) are the reference; this is how
the client follows them.

- **Registration, once.** `POST /api/v1/devices/register` on the first start for a server. The response's
  Remote ID becomes the device's ID everywhere (`device.json` gets `source: "server"`, mDNS advertises it, the
  tray shows it). Until then the locally generated ID keeps working on the LAN, and Home says so.
- **Login storage.** `server-credentials.dat` in the profile's data folder: device id, Remote ID and refresh
  token per server origin, encrypted with DPAPI for the current Windows user (plus an app-specific entropy).
  The access token (10 min) lives only in memory. Each `NEXDESK_PROFILE` has its own file, so two instances on
  one PC are two devices.
- **Tokens.** `server::account` does all token work under one async mutex: never two refreshes at once, the
  rotated refresh token is saved before the new access token is used. A refresh refused as lost
  (`invalid_refresh_token`, `refresh_token_reused`, …) means a new registration and a **new Remote ID**; network
  errors keep the old token (retrying it within 30 s is safe).
- **WebSocket.** `wss://…/api/v1/ws`, TLS checked against Mozilla's roots (rustls + ring; no way to accept an
  invalid certificate), `TCP_NODELAY`. Handshake `auth.required` → `auth.authenticate` → `auth.success` →
  `device.register` → `device.registered`, each step within 10 s; then `device.heartbeat` every
  `heartbeat_interval_ms` from the server. Silence longer than `heartbeat_timeout_ms` counts as a lost
  connection. Server pings are answered while the stream is read.
- **Reconnecting.** `retry_after_ms` if the server gave one, otherwise 1 s → 30 s with ±30 % jitter; reset after
  a successful registration. `token_expired` / `credentials_revoked` refresh and reconnect at once.
  `superseded`, `blocked`, `deleted`, `device_blocked` and a missing enrollment key stop until the user presses
  *Reconnect* (Settings → Connection). Changing the server address or the computer name reconnects.
- **Status.** `ServerStatus { state: connecting | online | retrying | stopped, address, problem, retryAtMs }`,
  event `server://status`. Sidebar and Home combine it with the LAN listener: *Online* (server),
  *Local network only* (server unreachable, LAN listener up), *Unavailable*, *Offline*.
- **Enrollment key.** Read at build time from `TEZCONNECT_ENROLLMENT_KEY`; never in the repository. Without it
  the field is not sent (the server is in open registration).

- **Allow incoming.** Settings → Security → *Allow incoming connections* (`allowIncoming`, default on). The client
  stores it on the server with `PUT /api/v1/devices/me/settings {"allow_incoming": …}` after sign-in and on every
  change, so the server refuses requests before they arrive; the host and the LAN listener refuse them too
  (LAN reject reason `disabled`).

### Sessions through the server (`server::sessions`)

A session through the server uses the same `SignalingChannel` as on the LAN, so `session::host` and
`session::viewer` run one flow for both. `SessionHub` translates between the channel's messages and the server's:

| Session layer (`SignalMessage`) | Server | Notes |
|---|---|---|
| viewer starts | `session.request {remote_id}` → `session.created` | waits 15 s; host gets `session.incoming` |
| `Accept` (host) | `session.accept {}` | both receive `session.accept` with their own `ice_servers` → `IceServers`; the viewer also gets `Accept` with the host's name |
| `Reject` declined / busy / disabled | `session.reject {reason: rejected / busy}` | `timeout` is not sent: the server ends it (`accept_timeout`) |
| `Offer` / `Answer` | `session.offer` / `session.answer {sdp}` | the host (str0m) offers, the viewer answers, as on the LAN |
| `Candidate` | `session.ice_candidate` | accepted by the host (buffered until the answer); our viewer puts its candidates in the SDP |
| `Connected(type)` | `session.connected {connection_type}` | the viewer sends it when WebRTC is up (`direct`/`relay` from `getStats()`); the server ends sessions without it after 45 s |
| `Bye` ended / error | `session.end {reason: user_ended / connection_failed}` | sent on every exit path, not only when the user ends |
| — | `session.ended {reason}` | → `Reject`, `Bye` or `Ended(SessionEnd)` (`offline`, `terminated`, `noDirectPath`, `connectionLost`, …) |
| — | `session.error`, `permission.denied` | request errors → `offline` (`target_unavailable`), `busy`, `incomingDisabled`, `tooManySessions`, `rateLimited` |

- **Which way.** By ID while the server is *online*: through the server. If the server answers
  `target_unavailable`, the ID is also looked up on the LAN (the other computer may be offline from the server
  but on this network); not found there either → *The computer is offline*. Server not online, or connecting
  by IP address → LAN as before.
- **ICE.** Both sides trickle candidates (`session.ice_candidate`, then `session.ice_complete`). The host sends
  its offer at once with host candidates and adds server-reflexive (STUN, retried for 4 s) and its own TURN relays
  (UDP, TCP, TLS — `webrtc::turn`) as they come; the viewer answers at once and trickles what Chromium gathers.
  The host restarts ICE (up to twice) when no path comes up or a path is lost, and renews TURN credentials before
  they expire. Details, logs and limits (in Russian): [ICE.md](ICE.md).
- **Signaling drops.** A lost WebSocket does not end a session: the media runs directly, routes stay, outgoing
  messages queue until the reconnect. After `device.registered`, sessions missing from `active_sessions` end
  with *Connection lost* (the server drops a participant after 20 s). A `session.request` still waiting for its
  answer fails on a drop.
- **Not yet:** retrying `session.request` with the same `request_id` after a reconnect.

## Firewall

Windows Defender Firewall asks the first time Tez Connect listens (TCP 47800) and opens UDP sockets. Allow it on
**private** networks on the host. If the prompt was dismissed, connections fail with *Device not reachable* or
*A direct connection could not be established*; allow `tezconnect.exe` in *Windows Security → Firewall → Allow an app*.

## Security notes

- Every incoming request needs an explicit Accept on the host; there is no unattended mode. The approval dialog
  focuses Decline, Esc declines, and the request is declined automatically after 30 s (through the server:
  `accept_timeout_ms` from `session.incoming`).
- One session at a time; a second request while busy is rejected with `busy`.
- Through the server, the host's addresses reach the viewer only after Accept (the server refuses SDP and ICE
  before it), and the viewer's IP address is never shown to the host. SDP is relayed unchanged, so the planned
  verification code works against a compromised server too.
- Media and the data channel are always encrypted (DTLS-SRTP / DTLS-SCTP).
- LAN signaling itself is plaintext. Stage 5 adds a short verification code derived from both DTLS fingerprints,
  shown on both screens, to detect SDP tampering, plus rate limiting of incoming requests.
- Names from the network are sanitized (control characters removed, 64 characters max); SDP from the WebView is
  limited to 32 KiB.

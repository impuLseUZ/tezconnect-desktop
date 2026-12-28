# Testing

## Automated

| Suite | Command | Covers |
|---|---|---|
| Rust unit tests | `cd src-tauri; cargo test` | Remote ID generation/parsing/serde, identity persistence, atomic JSON store and corruption recovery, settings validation/defaults/persistence (incl. LAN port), history ordering/cap/removal, profile validation, monitor selection, bitrate model and even-size fitting, H.264 Annex-B splitting and codec string, pipeline stats, preview packet layout, signaling message format and validation, server session translation (request/accept/reject/end mapping, reconnect reconciliation), STUN request/response parsing, STUN answer on the ICE socket → trickled srflx, TURN codec (RFC 5769 long-term integrity and FINGERPRINT vectors, XOR addresses, ChannelData), MD5/HMAC-SHA1/CRC-32 vectors, TCP stream framing with split reads, allocation state machine against a mock server (401 challenge, 438 stale nonce, forged answers, UDP retransmission, permissions and 403, Send indication → ChannelData, refresh, release), UDP and TCP TURN links over loopback, TURN URL parsing, frame size limits, TCP channel over loopback, unreachable peer, ID/IP target parsing, session end → history outcome, bandwidth → encoder bitrate controller, input protocol validation (clamping, unknown fields and types refused, size limit), key → scan code map (E0 twins), picture fraction → desktop pixel → absolute coordinates (monitors left of the primary, round trip), held keys released, rate limit that never drops a release, SendInput structures, single instance, verification code (agreement across spellings, a swapped fingerprint changes it, roles matter), SHA-256 vector, LAN request rate limit, duplicate-ID detection, per-minute sharing summary, hello message validation and the host's hello, update manifest (newer / required / up to date, download link only https tezconnect.uz, broken and oversized manifests), version comparison |
| mDNS discovery | `cargo test -- --ignored discovery` | Advertise + resolve a Remote ID on this machine (real multicast) |
| WebRTC probe | `cargo run --release --example webrtc_probe` | str0m host ↔ Chromium viewer with real capture or a test clip (see below) |
| Capture benchmark | `cargo run --release --example capture_bench` | Real WGC capture + encoding on this PC (see below) |
| Session end stress | `cargo run --example capture_bench -- --restarts 70` | Starts and stops capture + encoding many times. Must finish with "… restarts without a crash"; before 0.3.1 NVIDIA's encoder crashed the program here |
| Rust lint | `cargo clippy --all-targets -- -D warnings` | |
| TypeScript | `npm run typecheck` | |
| Linux session | `.github/workflows/build-linux.yml` | Two installed copies connect to each other on an X11 screen and with a GNOME Wayland host: consent, picture, typing, clipboard both ways ([LINUX.md](LINUX.md)) |
| Frontend unit tests | `npm test` | Remote ID input grouping, duration/size/clock/bitrate formatting (incl. Uzbek dates and localized durations), same keys in uz/ru/en and every key resolves in each, Uzbek apostrophes, Russian plurals, preview packet parsing, removal of mDNS-hidden ICE candidates, direct/relay detection from WebRTC stats, viewer trickle (immediate answer, candidates out, early and restart candidates buffered, relay-only policy, no trickle on the LAN), remote input (letterbox/pillarbox picture rectangle, fractions, buttons, wheel units, local F11, host control message), log line parsing, viewer per-minute summary, version comparison (numeric parts, pre-releases, build metadata) and notices, host hello parsing |

## Manual — stage 1 (single PC)

| # | Scenario | Expected |
|---|---|---|
| 1.1 | First launch | Window opens; dashboard shows a 9-digit ID in three groups; `device.json` created. |
| 1.2 | Restart the app | Same ID as before. |
| 1.3 | Click **Copy ID**, paste into Notepad | Nine digits without spaces; the button shows "Copied" with a check for ~1.5 s. |
| 1.4 | Disconnect Wi-Fi/Ethernet | Within ~3 s status turns **Offline**, signal trace becomes a dashed line; reconnect → **Online**. |
| 1.5 | Type `839245761` in *Connect to another device* | Displayed as `839 245 761`, counter 9/9. Type 5 digits and press Enter → "Enter all 9 digits of the ID (entered: 5)."; `012345678` → "An ID can’t start with 0."; this computer's own ID → "That’s this computer’s own ID…". |
| 1.6 | Settings → change computer name, Save | Dashboard "Computer name" updates; empty value falls back to the Windows name. |
| 1.7 | Toggle **Launch with Windows** | Entry appears/disappears in Task Manager → Startup apps; state survives restart. |
| 1.8 | Enable *Launch with Windows* + *Start in the tray*, sign out and in | Tez Connect is in the tray, window not shown. |
| 1.9 | Close the window with *Keep running…* on | Window hides, tray icon stays; tray → Show restores; tray → Quit exits. With the option off, closing exits. |
| 1.10 | Theme System/Light/Dark | Applies instantly; System follows Windows theme changes live. |
| 1.11 | Logs → Change… pick a folder | Path shown with "used after restart"; after restart new log files appear there. *Use default* reverts. |
| 1.12 | Corrupt `settings.json` (write `{x`) and start | App starts with defaults; broken file renamed to `settings.corrupt-<ts>.json`. |
| 1.13 | Resize window to minimum (880×600) | Sidebar collapses to icons; no horizontal scrolling; cards stack. |
| 1.14 | Two profiles (`NEXDESK_PROFILE=peer-b`) | Second instance has a different ID and its own settings. |

## Stage 2: capture benchmark

`cargo run --release --example capture_bench -- --seconds 10 --fps 30` measured on the development PC
(Windows 11, NVIDIA GeForce RTX 4060, one 2560×1440 display, normal desktop activity):

| Encoder | Output | Captured / encoded FPS | Capture→encoded latency | Process CPU | Memory |
|---|---|---|---|---|---|
| NVIDIA H.264 Encoder MFT (hardware) | 2560×1440, avc1.42C032 | 27.4 / 27.5 (content-driven) | 6.9 ms avg, 16 ms max | 0.3 % | 67 MB, flat |
| Microsoft software MFT (`NEXDESK_FORCE_SOFTWARE_ENCODER=1`) | 1920×1080 (downscaled), Constrained Baseline L4.0 | 27.9 / 28.2 | 5.5 ms avg, 13 ms max | 3.5 % | 124 MB, flat |

Both streams decode cleanly with `ffmpeg` (Constrained Baseline, yuv420p). At `--fps 60` the encoder kept up with
everything WGC delivered; reaching a steady 60 needs constantly changing content (e.g. a video playing).
These are measurements on one machine, not guarantees — rerun on the target hardware.

## Manual — stage 2 (single PC)

| # | Scenario | Expected |
|---|---|---|
| 2.1 | Home → Quick actions → *Check screen sharing* → **Start check** | Within ~1 s the screen appears; Performance shows encoder (hardware/software), resolution, codec, FPS, bitrate, delay, CPU. |
| 2.2 | Move windows / play a video | Shown FPS follows Captured FPS up to the limit in Settings → Picture. |
| 2.3 | Settings → Frame rate limit 15, restart the check | Captured FPS ≤ 15. |
| 2.4 | Fit / 100% / full screen / Esc | Picture letterboxed; 100% shows 1:1 pixels with scrollbars; full screen fills the monitor; Esc exits. |
| 2.5 | Two displays: pick Display 2 | Second display is captured. |
| 2.6 | Unplug or switch off the captured display during the check | Message "The display was disconnected…"; capture stops cleanly; Start works again with another display. |
| 2.7 | Change display resolution during the check | Picture continues at the new resolution after a short pause. |
| 2.8 | `NEXDESK_FORCE_SOFTWARE_ENCODER=1` | Badge shows *Software encoder*; picture ≤ 1920×1080. |
| 2.9 | Leave the page while capturing | Capture stops (log: "screen capture stopped"). |
| 2.10 | Run the check for 30 min | Memory in Performance stays flat; no errors in the log. |

## Stage 3: WebRTC probe

Measured on the development PC with `webrtc_probe` and the built-in Chromium of the Claude desktop app as the
viewer (same engine family as WebView2), on one PC over its LAN address:

| Check | Result |
|---|---|
| ICE + DTLS connected | 440–545 ms after the offer was requested |
| Test clip 1280×720, 30 fps, 3 Mbit/s (`--file`) | 30 fps decoded, 3.0 Mbit/s, 0 packets lost, 0 NACK/PLI, jitter-buffer delay ~33 ms, picture intact |
| Real screen 2560×1440, NVENC | decoded at full resolution, 0 loss; estimate rose to 20 Mbit/s while the screen changed and settled at the 2 Mbit/s padding floor on a still screen |
| Before the immediate-timeout fix | the same clip arrived at 6 fps / 0.6 Mbit/s with 155–180 ms buffering (pacer waited for OS timers) |

The probe bypasses the approval step and the app window; the full flow is the manual scenarios below.

## Manual — stage 3 (two Tez Connect instances)

Use two PCs on one network, or one PC with two profiles (`NEXDESK_PROFILE=peer-b`, see DEVELOPMENT.md).

| # | Scenario | Expected |
|---|---|---|
| 3.1 | Settings → Network on both | *Ready*, "Listening on port 47800" (second profile on the same PC: 47801). |
| 3.2 | Viewer: enter the host's ID → Connect | Steps advance: finding → contacting → waiting for acceptance. Host: window comes to the front, dialog with the viewer's ID, name, IP and a 30 s countdown; Decline is focused. |
| 3.3 | Host: Accept | Within ~1–2 s the viewer shows the host screen; host shows the green banner "… is viewing your screen" with time, resolution, FPS, bitrate, round trip. |
| 3.4 | Viewer: Fit / 100% / full screen / Esc, Connection details | Picture letterboxed / 1:1 / fills the monitor; toolbar hides in full screen until the mouse moves; details show FPS, bitrate, round trip, loss, buffer delay, decoder. |
| 3.5 | Host: play a video or move windows | Viewer FPS follows; bitrate rises; no growing delay. |
| 3.6 | End from the host banner | Viewer: "Session ended — The other computer ended the session." Host: toast "Screen sharing ended". Both histories show *Completed* with the duration. |
| 3.7 | End from the viewer | Host banner disappears, toast "… ended the session". |
| 3.8 | Host: Decline (or Esc) | Viewer: "Request declined". Host history: *Rejected*. |
| 3.9 | Host: do nothing for 30 s | Dialog closes; viewer: "No answer". |
| 3.10 | Viewer: Cancel while waiting | Host dialog closes; both: *Cancelled*. |
| 3.11 | Connect to an ID that is not running | "Device not found" after ~4 s, with *Try again*. |
| 3.12 | Use IP address (`192.168.x.y`, or `:47801` for the second profile) | Same flow as by ID; history shows the host's real ID after acceptance. |
| 3.13 | Third instance connects while a session runs | It gets "The device is busy". |
| 3.14 | Unplug the host's network during a session | Within ~10 s both sides end with *Connection lost* (*Interrupted* in history). |
| 3.15 | Host window closed to tray, then a request arrives | Window opens and flashes; dialog is shown. |
| 3.16 | Firewall prompt dismissed on the host | Viewer: "Device not reachable" or "A direct connection could not be established"; allowing Tez Connect fixes it. |

## Manual — server connection

Needs internet access from Uzbekistan (the server filters by country; a foreign VPN fails). Use a separate
profile for experiments (`NEXDESK_PROFILE=srv-a`): each registration creates a device, and the server allows
10 registrations per hour per IP.

| # | Scenario | Expected |
|---|---|---|
| S.1 | `curl https://go.tezconnect.uz:3477/health` | `{"status":"ok",…}` |
| S.2 | First start of a new profile | Sidebar: *Connecting* → *Online*. Home shows a new ID; the help text no longer mentions the local network. `server-credentials.dat` appears in the profile's data folder; the log has "registered on the server". |
| S.3 | Restart the app | Same ID immediately, no new registration in the log. |
| S.4 | From another device: `GET /api/v1/devices/<id>/status` | `online` while the app runs; `offline` ~45 s after quitting. |
| S.5 | Unplug the network for 20 s, plug it back | *Offline* → *Local network only* / *Connecting* → *Online* within ~30 s. |
| S.6 | Start a second instance with a copy of the same profile folder | The first one stops with "started elsewhere"; *Reconnect* takes the login back. |
| S.7 | Settings → Connection → Server address `http://example.com` | "The address must start with https://"; nothing saved. |
| S.8 | Server address with a wrong host (`https://example.com`) | *Local network only*, the reason in the tooltip and Settings; it keeps retrying (up to every ~30 s). Restore the address → *Online* with the original ID. |
| S.9 | Copy `server-credentials.dat` to another Windows account | It cannot be read; the file is moved aside and the device registers again. |

## Manual — sessions through the server (two PCs)

Both PCs online with Tez Connect (*Online* in the sidebar). For a real test put them in **different networks**
(e.g. one on a phone hotspot); on one LAN the video goes directly anyway. Server docs §10 list the same checks.

| # | Scenario | Expected |
|---|---|---|
| B.1 | Viewer enters the host's ID | Steps: *Connecting* ("through the Tez Connect server") → *Waiting for permission*; no LAN lookup step. The host's dialog shows the viewer's name and ID, no IP address, counting down from 30. |
| B.2 | Host accepts | Video within a few seconds. Host log: "public video connection candidate"; viewer log: "video connection established" with `Direct` or `Relay`; the server confirms ("the server confirmed the connection"). |
| B.3 | Either side ends | Both sides show the end at once; history on both. |
| B.4 | Host declines / waits 30 s | Viewer: *Request declined* / *No answer*. |
| B.5 | Host: Settings → Security → *Allow incoming connections* off | Viewer gets *Connections are turned off* immediately; the host sees nothing. Turn it back on → requests arrive again. |
| B.6 | ID that is not running anywhere | *The computer is offline* (after a short LAN lookup). |
| B.7 | During a session unplug the viewer's network for 5–10 s | Video freezes and continues; the session is not ended. |
| B.8 | Same as B.7 but for over 30 s | The session ends with *Connection lost* on the host. |
| B.9 | Viewer's network blocks UDP except to the TURN server (or a symmetric NAT) | Connection through TURN: viewer log `Relay`. |
| B.10 | Server stopped/unreachable on both PCs, same LAN | Connecting by ID falls back to the LAN lookup as before. |

## Manual — connection through the internet (two PCs, [ICE.md](ICE.md))

For each case note `connection_type` from the viewer log, the time to the first frame and the host's
"selected candidate pair" line. Hidden switches are environment variables set before starting `tezconnect.exe`.
Remember the server limit: 10 device registrations per hour from one IP.

| # | Scenario | Expected |
|---|---|---|
| C.1 | Both PCs on one network | `Direct`; host path `host … → host …` (or prflx) |
| C.2 | Host outside, viewer on the TURN server's own local network | Connects; usually viewer relay ↔ host srflx (`Relay`) |
| C.3 | Host on the TURN server's local network, viewer outside | Connects through the host's relay (`relay <server>:… → srflx …`) |
| C.4 | Host with `NEXDESK_HOST_RELAY_ONLY=1` | Host log offers only relay candidates; connects through the host relay |
| C.5 | Host on a phone hotspot | Connects (srflx or relay) |
| C.6 | Host's outgoing UDP blocked (Windows Firewall rule, only with the owner's consent; removed after the test) | Host log: UDP relay fails, TCP or TLS relay ready; connects through it |

## Manual — remote control (two PCs, [INPUT.md](INPUT.md))

Do not test through RDP with the RDP window minimized: the remote session stops drawing and input lags.

| # | Scenario | Expected |
|---|---|---|
| R.1 | Request with "Allow mouse and keyboard control" on (default) → Allow | Viewer toolbar shows "Control"; host bar shows the pointer icon and "Withdraw control". |
| R.2 | Viewer: move, click, double-click, right-click (context menu on the host), drag a window, select text | The host pointer follows the picture exactly in Fit, 100 % and full screen, also over black bars (nothing is sent there). |
| R.3 | Viewer: wheel up/down in a long page, shift+wheel or a tilt wheel sideways | Scrolls by notches in the right direction. |
| R.4 | Viewer: type in Notepad on the host with the host in Russian layout and the viewer in English | Russian text appears (keys are physical positions). Ctrl+C / Ctrl+V, Alt+F4, Tab, Esc, arrows, Home/End, numpad with NumLock work. |
| R.5 | Viewer holds Shift, then Alt+Tabs away on its own PC | Host log: "releasing held keys"; the host's Shift is not stuck. |
| R.6 | Host: "Withdraw control" during the session, then "Allow control" | Viewer toast and toolbar "View only" / "Control"; input stops / resumes at once. |
| R.7 | Request with the switch off → Allow | Viewer "View only"; nothing happens on the host when clicking. |
| R.8 | Settings → Security → "Allow control by default" off, then a request | The switch in the request starts off. |
| R.9 | Host opens an elevated window (e.g. Task Manager as admin) | Input over that window is refused; host log warns once (UIPI). |
| R.10 | Unplug the viewer's network while holding a key | Host releases it ("the connection was interrupted"); nothing stays pressed. |
| R.11 | Older Tez Connect on one side | Viewer shows "View only"; the session still works. |

## Manual — security (stage 5, [SECURITY.md](SECURITY.md))

| # | Scenario | Expected |
|---|---|---|
| V.1 | Connect (server or LAN), host accepts | Host bar and viewer toolbar show the same six-digit code ("Code 482 913"); the same code is in both logs (`verification code`). |
| V.2 | ICE restart during the session (unplug the network for a few seconds) | The code stays the same. |
| V.3 | Host: Tez Connect closed to the tray, or behind other windows; a request arrives | A small "connection request" window opens on top of everything, centred; the main window stays hidden. |
| V.4 | Request window: close it with ✕ | Request declined; viewer sees "Request declined". |
| V.5 | Request window: Allow / Decline / Esc / wait 30 s | Window closes in every case; the outcome as before. |
| V.6 | From one LAN address send 6 requests within a minute (cancel each) | The 6th is refused at once ("The device is busy"), no prompt; host log `too many connection requests: refused`. |
| V.7 | Copy the data folder `%APPDATA%\uz.tezconnect.nexdesk` to a second PC on the same LAN (test only), start both | Within ~30 s both show "Another computer on the network has this ID" with the other's address. |
| V.8 | V.7, then "Get a new ID" on one of them | It gets a new ID from the server within seconds; the warning disappears after the next check (≤ 10 min). |

## Manual — versions ([VERSIONS.md](VERSIONS.md))

| # | Scenario | Expected |
|---|---|---|
| U.1 | Both PCs on 0.2.0 | No version notice; viewer "Connection details" shows the other side's version 0.2.0. |
| U.2 | One PC on a build before 0.2.0 | No version notice (the old build sends no version); "Connection details" shows "—" for the other side's version. |
| U.4 | Website without `latest.json` | No update notice anywhere; Settings → About has no "Updates" row. |
| U.5 | `latest.json` with `latest` newer than this build | Sidebar "Version … is available" (tooltip: notes); Settings → About → Updates with Download / Check; Download opens the link in the browser. |
| U.6 | `latest.json` with `minimum` above this build | Yellow bar above the window "This version of Tez Connect is out of date" with Download. |
| U.3 | Build one PC as 0.2.1 (test only) | The 0.2.0 side: "You have Tez Connect 0.2.0, the other side has 0.2.1. Update…"; the 0.2.1 side: "The other side has an older Tez Connect…". |

## Soak (two PCs, one hour)

| # | Scenario | Expected |
|---|---|---|
| S.1 | One session for 60 min with control, a video playing on the host part of the time | No errors in either log; each minute `sharing: last minute` and `viewer UI: last minute`: `fps_min` not stuck at 0, `memory_mb` not growing steadily, `buffer_ms` and `rtt_ms` not creeping up; the session ends cleanly from either side. Record CPU, memory and FPS from the lines. |

## Manual — languages and design

| # | Scenario | Expected |
|---|---|---|
| L.1 | First start of a new profile | Interface in Uzbek; tray menu "Tez Connectni ochish / Tez Connectdan chiqish". |
| L.2 | Settings → General → Language → Русский, then English | Whole UI switches at once, including tray menu and the folder-picker title; choice survives a restart. |
| L.3 | Russian UI | All text in Medeo Sans (no fallback to Segoe UI); IDs look the same as in Uzbek (Inter figures). |
| L.4 | History with old entries, in each language | Days grouped as Bugun / Kecha / "30-noyabr, 2026" (ru "30 ноября 2026 г.", en "30 November 2026"); durations in the language. |
| L.5 | Enter this computer's own ID | Message in the current language ("Bu shu kompyuterning oʻz IDsi…"). |
| L.6 | Light / dark theme at 860×560 and 1120×720, Windows scaling 100 / 125 / 150 % | ID never wraps; Home stacks below ~1000 px window width; nothing overlaps or scrolls sideways. |
| L.7 | Keyboard only: Tab through sidebar, Home, History filters, Settings | Visible blue focus ring everywhere; arrow keys move Theme / Direction / FPS choices; Esc cancels on the connection screen. |
| L.8 | History: search "sklad", then a part of an ID, then filters | Rows narrow as you type; "N of M" shown; no match → "Nothing matches" with Reset filters. |
| L.9 | Remote session toolbar | Bars and tooltip show quality and round trip; "View only" or "Control" with a tooltip; Fit / 100 %; full screen hides the toolbar after 2.5 s (while controlling it returns only at the top edge). |

## Manual — later stages (two Windows PCs on one LAN)

Filled in as stages land. Final MVP acceptance follows the criteria in the specification:
start on both PCs → persistent IDs → connect by ID over LAN → approval required on host → real-time video →
mouse and keyboard control → end session safely from either side → 1-hour soak without errors, with CPU, memory
and FPS recorded.

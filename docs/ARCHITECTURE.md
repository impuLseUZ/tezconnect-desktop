# Architecture

Tez Connect is a Tauri 2 application: a Rust core owns all system logic, and a React UI renders state and sends
user intent through typed IPC commands. The frontend never touches the OS directly.

```
┌──────────────────────────── React (WebView2) ────────────────────────────┐
│ pages/  →  components/  →  stores/ (zustand)  →  services/ (only IPC)    │
└───────────────────────────────────┬──────────────────────────────────────┘
                                    │ invoke() / events
┌───────────────────────────────────▼──────────── Rust (src-tauri) ────────┐
│ commands/  thin handlers: validate → call domain → map errors            │
│ app/       bootstrap, tray, window lifecycle                             │
│ device/    RemoteId, DeviceIdentity, SystemInfo                          │
│ storage/   json_store (atomic), settings, history, paths                 │
│ capture/   monitors; Windows Graphics Capture / ScreenCaptureKit         │
│ encoder/   Media Foundation / VideoToolbox H.264, Annex-B helpers        │
│ media/     capture → encode pipeline thread, stats, MediaSink trait       │
│ network/   LAN availability                                              │
│ signaling/ protocol, LAN TCP transport, mDNS discovery                   │
│ session/   session manager, host and viewer flows, LAN listener          │
│ webrtc/    str0m host peer, bandwidth → encoder bitrate                  │
│ utils/     logging, time, lock helpers                                   │
│ planned:   input/ security/                                              │
└──────────────────────────────────────────────────────────────────────────┘
```

## Rust core (`src-tauri/src`)

| Module | Responsibility |
|---|---|
| `lib.rs` | Builds the Tauri app: plugins, setup hook, window events, command registry. |
| `app::bootstrap` | Startup order: resolve paths → load settings → init logging → load identity/history → manage state → tray → network monitor → show window (unless started hidden by autostart). |
| `app::tray` | Tray icon with *Show* / *Quit* in the interface language (`app::texts`); tooltip shows the Remote ID. |
| `app::window` | Close-to-tray behaviour driven by `Settings::close_to_tray`; closing the request window declines. |
| `app::can_host()` | `true` on Windows, macOS and a Linux desktop: elsewhere the app only connects out; incoming connections are off on the server and refused on the LAN, host settings are hidden. |
| `app::permissions` | macOS «Screen Recording» and «Accessibility» (`CGPreflight…`/`CGRequest…Access`); commands `get_host_permissions` / `request_host_permission`, which opens the System Settings page once macOS stops prompting ([MACOS.md](MACOS.md)). |
| `app::package` | Installed as MSIX (Microsoft Store): detects the package identity, start at sign-in through the package's `StartupTask`, no website update check (the Store updates). See [STORE.md](STORE.md). |
| `app::approval` | Separate always-on-top window (`approval`, route `#/approval`) for an incoming request; same WebView2 arguments as the main window; closed when the approval step ends. |
| `app::single_instance` | One running copy per Windows user and profile (named event `Local\uz.tezconnect.nexdesk.instance.<profile>`); a second launch shows the running window and exits. Two copies on the same data would log in with the same credentials, and the server would revoke one, which then registers under a new Remote ID. |
| `commands::*` | IPC surface. No business logic; each returns `AppResult<T>`. |
| `input::protocol` | Messages on the `input` data channel (JSON): viewer → host move / button / wheel / key / release, host → viewer `control {allowed}`; both ways `clipboard {text}`. Closed, validated shapes; nothing is executed. |
| `clipboard` | Copied text shared both ways while control is allowed: `ClipboardSync` (a thread that polls the change counter every 300 ms, reads text only after a change, writes text from the other side, skips its own echo and text marked private by password managers; up to 64 KB), `ViewerClipboard` for the viewer. Windows: Win32 clipboard API; macOS: `NSPasteboard` through `objc2`. See [INPUT.md](INPUT.md). |
| `commands::clipboard` | Viewer: `set_clipboard_sharing(on)` (only while viewing and with the setting on; reports copies as `clipboard://copied`), `write_clipboard(text)`. |
| `files` | File transfer on the `files` data channel, both ways while control is allowed: `protocol` (`file` / `end` / `cancel` / `saved` / `refused`), `Receiving` (safe names, `.part` file, never replaces an existing file, Mark of the Web / quarantine), `read` (a thread reading the file to send), `ViewerFiles` for the viewer. Received files go to DownloadsTez Connect. See [FILES.md](FILES.md). |
| `session::files` | `HostFiles`: the host's side, run by the session task — one file each way at a time, a writer thread per received file, the list for the interface (`files://transfers`). |
| `commands::files` | Host: `pick_files_to_send`, `cancel_file_transfer`. Viewer: `receive_file_start` / `write` (raw bytes) / `finish` / `abort`. Both: `reveal_received_file` (only files in the received folder). |
| `input::keymap` | `KeyboardEvent.code` → scan code set 1 (+ E0 flag), so the host's keyboard layout decides the character. |
| `input::mapping` | Fractions of the shared picture → desktop pixel of the shared monitor → `SendInput` absolute virtual-screen coordinates. |
| `input::state` | Actions per message, held keys/buttons (let go on release, withdrawal, disconnect, end), 600 messages/s limit that never drops a release. |
| `input::windows` | `Injector`: `SendInput` on its own thread; logs when Windows refuses (UIPI, secure desktop). |
| `input::mac_keys` | Scan code → macOS virtual key (`kVK_*`) and modifier flags; platform-neutral so it is tested everywhere. |
| `input::macos` | `Injector`: `CGEvent` posted at the HID tap on its own thread. Keeps what `SendInput` does not need: dragged events while a button is held, modifier flags on every event, click state for double clicks, wheel remainder. Reports a refusal when Accessibility is not allowed. A Mac host adds `macHost` to its hello; a PC viewer then swaps Ctrl and the Windows key so Ctrl+C copies on the Mac. |
| `update` | Reads `https://tezconnect.uz/download/latest.json` (30 s after start, every 6 h, on demand): newer version available, below the minimum; download links limited to https tezconnect.uz. Event `update://status`. |
| `security::verification` | Six-digit verification code from the host's and the viewer's DTLS fingerprints (SHA-256 via CNG); both sides compute it from the same offer and answer. |
| `security::password`, `security::access` | Access password: SCRAM-like proof with Argon2id bound to both DTLS fingerprints; what is kept, and the limits on wrong passwords. `session::gate` holds a request open until the password or the person here decides; `app::indicator` is the bar on top of the screen meanwhile. See [SECURITY.md](SECURITY.md). |
| `security::rate_limit` | LAN connection requests: 5 a minute per address, 30 in total. |
| `service` | Optional Windows service. `manage`: install, remove, state; `run`: the pipe and who may use it; `helper`: SYSTEM process in the user's session, one per remote session, that applies input and copies desktops other than the user's; `link` (`Elevated`): the session's end of the pipe. The same exe, copied to Program Files as `tezconnect-service.exe`. See [SECURITY.md](SECURITY.md). |
| `session::summary` | Host: one "sharing: last minute" log line (FPS, bitrate, CPU, memory, RTT, loss). |
| `session::control` | Host: applies input only while control is allowed and the session is active; starts the injector on first use. |
| `device::remote_id` | `RemoteId` newtype: 9 digits, first digit non-zero, CSPRNG generation, parsing of grouped input, serialized as a digit string. |
| `device::identity` | `DeviceIdentity` persisted in `device.json`; created on first run with a local ID, replaced once by the ID the server assigns (`source: server`). |
| `device::info` | Host name, OS version, CPU, RAM via `sysinfo`. |
| `storage::json_store` | `load` (missing / found / corrupted → file moved aside) and atomic `save` (temp file + rename). |
| `storage::settings` | `Settings` with defaults, validation and normalization. Unknown/missing fields fall back to defaults. |
| `storage::history` | `HistoryStore`: in-memory list mirrored to disk, capped at 500 entries. |
| `storage::paths` | Data/log directories, optional dev profile (`NEXDESK_PROFILE`). |
| `network::status` | Detects non-loopback IPv4 addresses; background task emits `network://status` on change. |
| `capture` | `MonitorInfo`, `choose_monitor`. Windows backend in `capture::windows`: `d3d::GpuDevice` (one hardware D3D11 device, multithread-protected, plus its WinRT wrapper), `monitors` (EnumDisplayMonitors + effective DPI), `wgc::WgcCapture`. |
| `capture::macos` | ScreenCaptureKit (macOS 12.3+): displays listed with Core Graphics in points (the space `CGEvent` uses); `SCStream` scaled to the stream size, NV12 (`420v`), cursor shown, queue depth 8; complete frames only, newest in a `FrameSlot`. Listing shareable content is where macOS checks Screen Recording. |
| `capture::windows::wgc` | Windows Graphics Capture of one monitor. `FrameArrived` runs on a WinRT thread-pool thread: drops frames above the FPS limit, GPU-copies the frame into a texture we own and publishes it to a single-slot `FrameSlot` (newest frame only — no backlog, low latency). Handles resolution changes (`Recreate`) and monitor disconnect (`Closed` → `CaptureEnd::MonitorDisconnected`). Drop releases everything. |
| `encoder` | `EncodedFrame`, `EncoderConfig`, `target_bitrate` (bits-per-pixel model per quality), `fit_even`. `h264` splits Annex-B, finds SPS, builds the `avc1.PPCCLL` codec string. |
| `encoder::windows::nv12` | D3D11 video processor: BGRA → NV12 (BT.709, studio range) with optional downscale, into a ring of 4 GPU textures. |
| `encoder::windows::mf` | `MfH264Encoder`. Tries hardware MFTs first (NVENC/QSV/AMF) with GPU textures through `IMFDXGIDeviceManager`; these are **async** — input only after `METransformNeedInput`, exactly one `ProcessOutput` per `METransformHaveOutput`. Falls back to the Microsoft software MFT (sync, system memory, capped at 1080p). Low-latency CBR, no B-frames, GOP = 5 s, keyframe on demand, runtime bitrate changes, SPS prepended to keyframes if the encoder keeps it out of band. |
| `encoder::macos` | `VtH264Encoder`: VideoToolbox, hardware, low-latency rate control when available, Constrained Baseline, no reordering, GOP 5 s, forced keyframes, runtime bitrate. AVCC output rewritten to Annex-B with SPS/PPS before keyframes. |
| `media` | `start(PipelineConfig, impl MediaSink) -> PipelineHandle`. Windows and macOS each have their own loop (`media::windows`, `media::macos`). One OS thread per pipeline: waits for a new frame (≤4 ms), converts, encodes, polls async output, re-sends the last frame after 1 s of a still screen, rebuilds the chain on resolution change, emits `PipelineStats` every second. `PipelineHandle` drop = stop + join. |
| `media::stats` | `StatsWindow` (fps, bitrate, capture→encoded latency) and `ProcessMonitor` (process CPU %/memory via sysinfo). |
| `signaling` | `SignalMessage` protocol (JSON, `type`-tagged), `SignalingChannel` (typed queues over the LAN or the server; `peer()` is `None` through the server), `lan_tcp` (length-prefixed frames, listener with port fallback), `discovery` (mDNS advertise/resolve by Remote ID). See [NETWORK.md](NETWORK.md). |
| `webrtc::host` | `HostPeer`: str0m `Rtc` + one UDP socket per LAN address (plus a server-reflexive candidate through the server); offer with an H.264 sendonly track and the `input` and `files` data channels; feeds packets/timeouts, sends frames, emits `PeerEvent`s (connected, keyframe request, bandwidth estimate, stats, closed). |
| `webrtc::stun` | STUN Binding request/response for the host's server-reflexive candidates (sent and matched by `webrtc::host`). |
| `webrtc::turn` | Host TURN client (RFC 8656): message codec, CNG hashes, TCP/TLS framing, sans-I/O allocation state machine, UDP/TCP/TLS links. See [ICE.md](ICE.md). |
| `webrtc::bitrate` | `BitrateController`: bandwidth estimate → encoder bitrate (85 % headroom, quality ceiling, fast decrease / spaced increase). |
| `server` | Tez Connect server: `config` (address → API/WebSocket URLs, enrollment key from the build), `api` (register, refresh), `credentials` + `dpapi` (encrypted login per server), `account` (one refresh at a time), `protocol` (v1 envelope and payloads), `connection` (handshake, heartbeat, reconnect policy, `ServerStatus`, `allow_incoming`), `sessions` (`SessionHub`: `session.*` ↔ `SignalingChannel`). See [NETWORK.md](NETWORK.md). |
| `session` | `SessionManager` (Tauri state): one session at a time, `SessionSnapshot` published as `session://changed`, UI commands forwarded to the session task, history written when a session ends. |
| `session::host` | Incoming request: hello checks → approval (30 s) → accept → offer/answer → on ICE+DTLS connected start the capture pipeline → stream with bitrate adaptation → teardown. |
| `session::viewer` | Outgoing request: resolve ID (or use an IP) → TCP → hello → wait for accept → pass the offer to the WebView → forward its answer → track its connection reports. |
| `session::listener` | Binds the LAN listener, starts mDNS advertising, hands connections to `session::host`. |
| `commands::session` | `get_session`, `connect_to_device`, `respond_to_request`, `set_remote_control`, `send_session_answer`, `report_viewer_state`, `end_session`. |
| `commands::preview` | Local preview: frames go to the WebView over a binary `Channel` (12-byte header + Annex-B), stream/stats/end events over a JSON `Channel`. |
| `error` | `AppError` (thiserror) serialized to the frontend as `{ code, message, key }`; `key` names a translated message for input errors (`errors.keys.*`). |
| `state` | `AppState` managed by Tauri: identity (`RwLock`, see `AppState::remote_id`), system info, `RwLock<Settings>`, `Mutex<HistoryStore>`, network status, local preview. `SessionManager` is managed separately. |

### Conventions
- No `unwrap()`/`expect()` in production code; lock poisoning becomes `AppError::Internal` (`utils::sync`).
- Locks are never held across `.await`.
- Platform-specific code goes into `*/windows/` modules behind `#[cfg(windows)]`, with a platform-neutral
  trait in the parent module (applies from stage 2: `ScreenCapturer`, `VideoEncoder`, `InputInjector`).
- IPC types use `#[serde(rename_all = "camelCase")]` and are mirrored in `src/types/index.ts`.

### IPC commands

| Command | Returns |
|---|---|
| `get_device_overview` | Remote ID, computer name, system info, network status |
| `validate_remote_id(input)` | Normalized 9-digit ID or `validation` error |
| `get_settings` / `update_settings(settings)` | `Settings` (autostart flag reflects the real registry state) |
| `list_history` / `delete_history_entry(id)` / `clear_history` | History entries, newest first |
| `get_app_info` | Version, runtime, data/log folders, profile |
| `open_link` | Opens the website or the Telegram feedback chat; the addresses are fixed in the program |
| `open_log_dir` / `pick_log_dir` | Opens Explorer / native folder picker |
| `read_log` | End of the newest log file (at most 1 MB / 4000 lines) for the in-app Log page |
| `log_ui_event(message)` | Writes a short diagnostic note from the interface into the log (target `nexdesk_lib::ui`) |
| `list_monitors` | Displays that can be captured |
| `start_preview(monitorId, frames, events)` / `stop_preview` / `request_preview_keyframe` | Local capture preview (stage 2) |
| `get_session` | Running session or the last one that ended |
| `connect_to_device(target)` | Starts an outgoing session to a Remote ID or IPv4 address; returns the first snapshot |
| `respond_to_request(sessionId, accept, allowControl)` | Host: accept/decline the pending request; whether mouse and keyboard control is allowed |
| `set_remote_control(sessionId, allowed)` | Host: allow or withdraw control during the session |
| `get_update_status` / `check_for_updates` / `open_update_download` | Update notice from the website's manifest; opens only its checked download link |
| `request_new_remote_id` | Registers this computer again under a new Remote ID (duplicate ID on the LAN) |
| `send_session_answer(sessionId, sdp)` / `report_viewer_state(sessionId, report)` | Viewer: WebView's answer and its connection state |
| `end_session(sessionId)` | End or cancel from this side |
| `get_server_status` | `ServerStatus` of the server connection |
| `reconnect_server` | Connect to the server again now (also after a stop such as *started elsewhere*) |

Events: `network://status` → `NetworkStatus { online, lanAddresses }`; `server://status` → `ServerStatus`;
`device://changed` when the Remote ID changed (server registration); `session://changed` → `SessionSnapshot`
(`role` host/viewer, `phase` resolving → connecting → awaitingApproval → negotiating → active → ended, `peer`,
`end` reason); `session://host-stats` → `HostStats` every second while sharing.

Preview frame packet (binary channel): `flags u8 (bit0 = keyframe) | 3 reserved bytes | pts_us i64 LE | Annex-B data`.
Preview events (JSON channel): `{type:"stream", info}` before the first frame, `{type:"stats", stats}` every second,
`{type:"ended", reason}` at the end (`stopped`, `monitorDisconnected`, `sinkClosed`, `error`).

## Frontend (`src`)

| Folder | Responsibility |
|---|---|
| `services/` | The only code that calls `invoke`/`listen`. `ipc.ts` converts Rust errors into `AppError`. |
| `stores/` | zustand stores for device overview and settings. |
| `hooks/` | `useBootstrap` (initial load + live network status), `useApplyTheme`, `useCopyId` (copy with in-place confirmation), `useDial` (start an outgoing session and open the connection screen). |
| `pages/` | Home, History, Settings, Preview ("Check screen sharing"), Session (outgoing session: progress, remote screen, outcome — full window, outside the shell). |
| `components/home/` | `YourDevice` (ID, Copy ID, readiness), `ConnectForm` (ID or IP with validation), `RecentConnections` (last five, connect again), `ThisComputer` (compact system facts). |
| `components/session/` | `IncomingRequestDialog` (host approval, rendered above every page), `HostSessionBanner` (always visible while this screen is shared, with End session). |
| `stores/session.ts` | Current `SessionSnapshot`, host stats; drives `viewerConnection` on every change. |
| `lib/viewerPeer.ts`, `lib/viewerConnection.ts` | Viewer `RTCPeerConnection`: answers the offer, exposes the stream, reports connected/failed to Rust, measures `getStats()`. Lives outside React so page changes do not drop the connection. |
| `lib/videoRenderer.ts` | WebCodecs `VideoDecoder` (hardware-preferred, `optimizeForLatency`) → canvas. Waits for a keyframe, skips to the next keyframe when the decode queue grows. |
| `components/ui/` | shadcn-style primitives on Radix (`radix-ui`), styled with Tailwind v4 tokens. |
| `components/common/` | App-specific building blocks (logo, page header, status dot, outcome badge, empty state, `ConnectionRow` shared by Home and History). |
| `locales/{uz,ru,en}.json`, `i18n/` | All UI strings (react-i18next). Uzbek (Latin script) is the default; the language is a setting stored in Rust. `applyLanguage` also sets `<html lang>`, which switches the Russian UI to Medeo Sans (Inter has no Cyrillic). |
| `styles/globals.css` | Design tokens (light/dark), fonts, base styles. |

### Design
A calm desktop tool rather than a dashboard: one working surface, few borders, colour only where it means something.

- **Shell**: a 208 px sidebar on the neutral canvas (Home, History, Settings; readiness and version at the bottom)
  and one white surface for the page. The minimum window is 860×560 (fits 1366×768 at 125 % scaling).
- **Home**: "Your device" (ID set large in Inter tabular figures, Copy ID that confirms in place, readiness in
  words) beside "Connect to another device" (auto-grouped ID field with a 0/9 counter, validation before the core
  is asked, switch to IP address). Below: recent connections (name, ID, time, duration, result, connect again) and
  one row of facts about this computer. Side by side from 768 px of content width, stacked below that.
- **Connection screen**: the target and four named steps (finding, connecting, waiting for approval, establishing a
  secure connection); the current one spins, finished ones get a check. The outcome is a title and a plain hint,
  with Try again where it can help. Esc cancels or goes back.
- **Remote session**: the picture fills the window under a 44 px toolbar: connection bars (good / fair / weak from
  round trip and loss), name, ID, session time, "View only", Fit / 100 %, connection details, full screen, End.
  In full screen the toolbar hides until the mouse moves.
- **Incoming request**: a plain dialog — who, ID and IP, what they will and won't be able to do, a countdown,
  Decline focused.
- **On air**: while this screen is shared, a graphite bar with a red dot sits above the whole window (viewer,
  time, End session).
- **History**: search by name or ID, direction and result filters, rows grouped by day with sticky day headers.
  **Settings**: General, Security, Connection, About, with a side index at wide widths. Only settings that work
  are shown (nothing that is not there yet).

Brand: the Tez Connect mark (two screens joined by a bridge) is drawn in `components/common/Logo.tsx`
(`LogoMark`, `AppIcon`, `Logo` with the wordmark); sources are `assets/logo-mark.svg` (colour) and `assets/logo.svg`
(app icon, white mark on blue; `npx tauri icon assets/logo.svg -o src-tauri/icons` regenerates the Windows icons).
Brand colours: blue `#0E63E6`, sky
`#4DB5FB`, navy `#13294B` (wordmark).

Tokens (`styles/globals.css`): neutral canvas `--background`, white `--surface`, navy-graphite text, the logo blue as
`--accent` for actions and focus (`--accent-text` for links on dark backgrounds), `--signal` / `--warning` /
`--danger` for state only, `--onair` for the sharing bar, `--stage` behind remote pictures. Fonts are bundled
(no CDN): **Inter** for UI text and IDs (`.digits`), **Medeo Sans** for page titles and all Russian text (Inter
has no Cyrillic), and the system monospace (Cascadia Mono / Consolas) only for addresses and paths (`.tech`).
Motion is limited to short state changes (160 ms entrance, spinners while waiting); no decorative loops.

## Media pipeline (capture + encode in stage 2, WebRTC transport in stage 3, input in stage 4)

Known limitations of capture on Windows:
- WGC delivers a frame only when the screen content changes, so "captured FPS" is low on a still screen.
  The pipeline re-sends the last frame every second so viewers always have a picture.
- Windows 10 draws a yellow border around a captured display; Windows 11 hides it.
- The UAC secure desktop and the lock screen are captured only where the optional service is on: its helper copies them
  with GDI, up to ten pictures a second, and the pipeline takes those instead of WGC frames while such a desktop is in front.
- The mouse cursor is drawn into the picture by WGC.
- The software encoder does not write colour information (VUI); hardware encoders signal BT.709.

```
HOST (Rust)                                              VIEWER (WebView2)
WGC capture (D3D11 texture)                              RTCPeerConnection
  → D3D11 VideoProcessor BGRA→NV12                         → hardware H.264 decode
  → Media Foundation H.264 (hardware MFT, SW fallback)     → <video>, fit/scale/fullscreen
  → str0m video track (GCC + pacer)      ── SRTP ──►
SendInput injector  ◄── DataChannel "input" ──────────── keyboard / mouse events
```

The viewer uses WebView2's native WebRTC stack so decoding stays hardware-accelerated and frames never cross
IPC. Signaling (SDP/ICE), approval and session state stay in Rust. See [NETWORK.md](NETWORK.md).
Remote control (stage 4) is described in [INPUT.md](INPUT.md).

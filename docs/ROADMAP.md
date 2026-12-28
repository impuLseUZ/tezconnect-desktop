# Roadmap

## MVP (desktop client, LAN)
- [x] Stage 1 — Foundation: UI kit, dashboard, settings, history storage, persistent Remote ID, tray, autostart
- [x] Stage 2 — Screen capture: WGC, monitor enumeration, FPS limit, H.264 via Media Foundation, local preview
- [x] Stage 3 — LAN connection: str0m host, WebView2 viewer, TCP signaling, mDNS discovery, approval, adaptive bitrate
- [x] Interface in Uzbek (Latin, default), Russian and English; redesigned UI with the Inter and Medeo Sans fonts
- [x] Desktop redesign: sidebar shell, brand-blue design system (light + dark) with the Tez Connect logo and name, Home with ID and connect side by side, step-by-step connection screen, session toolbar with connection quality, searchable History, grouped Settings
- [x] Server connection: registration with the server-assigned Remote ID, DPAPI-encrypted login, token refresh, signaling WebSocket with heartbeat and reconnect, status in the UI
- [x] Sessions through the server: `session.*` messages, ICE servers (STUN/TURN) for the viewer, server-reflexive candidate for the host, `session.connected`, allow-incoming setting, LAN fallback
- [x] Reliable connection through the internet: own TURN relays on the host (UDP/TCP/TLS), trickle ICE both ways, ICE restart, TURN credential renewal ([ICE.md](ICE.md))
- [x] Stage 4 — Remote control: mouse/keyboard over DataChannel, DPI and monitor-position mapping, stuck-key protection, control allowed per request and withdrawable during the session ([INPUT.md](INPUT.md)); control of the monitor being shown
- [x] Stage 5 — Security: always-on-top approval window, verification code from both DTLS fingerprints, LAN request
  rate limiting, LAN ID-collision warning with "Get a new ID", per-minute session summaries in the log ([SECURITY.md](SECURITY.md))
- [ ] Two-PC one-hour soak test (TESTING S.1)
- [x] Version 0.2.0; versions exchanged in the session with a notice when they differ ([VERSIONS.md](VERSIONS.md), step 1)
- [x] "New version available" from `tezconnect.uz/download/latest.json` (shown once the website publishes it)
- [ ] The peer's version before connecting and refusing outdated clients (needs the server, VERSIONS.md)

## After MVP
- VP8 encoder (libvpx) as an alternative codec
- [x] Monitor choice during a session, from both sides ([INPUT.md](INPUT.md))
- Colour signalling for the software encoder (it ignores BT.709 VUI hints; hardware encoders write them)
- DXGI Desktop Duplication fallback for systems where WGC is unavailable
- Backend API: accounts, address book, authorization
- [x] Access by password, without anyone at the computer; off by default, never stored or sent as text ([SECURITY.md](SECURITY.md))
- [x] Windows service, turned on in the settings: administrator windows, UAC prompts and the lock screen ([SECURITY.md](SECURITY.md))
- Ctrl+Alt+Del through that service; reaching a computer where nobody has signed in since it started
- [x] Win key and system shortcuts sent from a Windows viewer (low-level keyboard hook), shortcuts menu in the session ([INPUT.md](INPUT.md))
- Pause/Break and browser/launcher keys
- [x] Shared clipboard for text, both ways, while control is allowed ([INPUT.md](INPUT.md))
- [x] File transfer both ways while control is allowed, to DownloadsTez Connect ([FILES.md](FILES.md))
- Browsing the other computer's folders; resuming an interrupted file
- A view of all monitors at once
- [x] macOS, connecting only: portable hashes, apple-crypto, Keychain, file-lock single instance, host features hidden, Cmd as Ctrl ([MACOS.md](MACOS.md)); needs a build and a check on a Mac
- [x] macOS as a host: ScreenCaptureKit capture, VideoToolbox H.264, CGEvent input, Screen Recording and Accessibility permissions
- [x] Linux, X11 and Wayland, both connecting and being connected to ([LINUX.md](LINUX.md))
- Linux: encoding on the graphics card (VA-API), the clipboard portal for KDE, auto-update of the AppImage
- [ ] Microsoft Store: MSIX package (`src-tauri/msix`), StartupTask autostart, Store updates ([STORE.md](STORE.md)); waiting for the Partner Center identity
- [x] Auto-update of the copy installed on Windows, with the project's own signature ([VERSIONS.md](VERSIONS.md))
- Installers signed with a certificate (Windows, Apple); auto-update on macOS needs it
- Server sessions: retrying `session.request` with the same request id after a reconnect

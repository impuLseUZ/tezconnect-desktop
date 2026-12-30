# Tez Connect

Remote desktop for Windows: see and control another computer by its 9-digit ID, over the internet or the local
network. Built with **Rust**, **Tauri 2** and **React**. The website is [tezconnect.uz](https://tezconnect.uz).

- Every connection must be allowed by the person at the computer; mouse and keyboard control is a separate choice
  that can be withdrawn at any time.
- A six-digit verification code on both screens shows that nobody is in the middle of the connection.
- Video is captured with Windows Graphics Capture and encoded in hardware (H.264, Media Foundation); the viewer
  decodes it in WebView2. Connections go directly (WebRTC, ICE) or through a TURN relay when the direct path is
  blocked.
- While control is allowed, copied text is shared between the two computers and files can be sent both ways; each can
  be turned off in Settings → Security.
- Interface in Uzbek (Latin, default), Russian and English.
- macOS 12.3 or later: connects to other computers and can be connected to (screen sharing on the Mac is new and being tested); see [docs/MACOS.md](docs/MACOS.md).
- Linux (x86-64, X11 and Wayland): connects to other computers and can be connected to (new and being tested); see [docs/LINUX.md](docs/LINUX.md).

Internal code name: `nexdesk` (Cargo package, app identifier `uz.tezconnect.nexdesk`, mDNS service `_nexdesk._tcp`),
kept so existing data folders, autostart entries and LAN compatibility survive the rename.

## Download

- **Microsoft Store** — coming.
- **Website**: [tezconnect.uz](https://tezconnect.uz) (Windows installer, with its SHA-256).
- **GitHub**: [Releases](https://github.com/impuLseUZ/tezconnect-desktop/releases) — installers built by GitHub
  Actions from the tagged source, and (from 0.3.0) a portable `…_x64-portable.zip`: unpack it and run
  `tezconnect.exe`, nothing is installed. The portable copy keeps its settings and sign-in in `%APPDATA%`, the
  same as the installed app, so only one of the two runs at a time; it needs WebView2, which Windows 11 has.
  From 0.5.0 there are Linux packages too: `.deb`, `.rpm` and `.AppImage`.

The installer shows what the program sends and to whom before it installs anything; see [PRIVACY.md](PRIVACY.md).
The portable .zip carries the same notice as `NOTICE.txt`.

## Build from source

Requirements: Windows 10/11 x64, [Rust](https://rustup.rs) stable (1.92+) with the MSVC toolchain, Visual Studio
Build Tools ("Desktop development with C++" and a Windows SDK), Node.js 20+.

```powershell
npm ci
npm run tauri dev                            # run in development
npx tauri build --bundles nsis               # installer in src-tauri\target\release\bundle\nsis\
```

The client talks to the Tez Connect server at `go.tezconnect.uz` (registration, signaling, TURN). A build may set
`TEZCONNECT_ENROLLMENT_KEY` if a server requires one; official builds do not need it.

Microsoft Store package (MSIX): see [docs/STORE.md](docs/STORE.md).

## Checks

```powershell
npm run typecheck
npm test
cd src-tauri; cargo clippy --all-targets -- -D warnings; cargo test
```

GitHub Actions build Windows, macOS and Linux on every push (`.github/workflows`).

## Where data lives (Windows)

| What | Path |
|---|---|
| Remote ID | `%APPDATA%\uz.tezconnect.nexdesk\device.json` |
| Settings, history | `%APPDATA%\uz.tezconnect.nexdesk\settings.json`, `history.json` |
| Server login (encrypted with DPAPI) | `%APPDATA%\uz.tezconnect.nexdesk\server-credentials.dat` |
| Logs | `%LOCALAPPDATA%\uz.tezconnect.nexdesk\logs\` (also on the Log page in the app) |

## Documentation

[Architecture](docs/ARCHITECTURE.md) · [Network](docs/NETWORK.md) · [Connections through the internet (ICE/TURN)](docs/ICE.md) ·
[Remote control](docs/INPUT.md) · [Security](docs/SECURITY.md) · [Versions and updates](docs/VERSIONS.md) ·
[Testing](docs/TESTING.md) · [Development](docs/DEVELOPMENT.md) · [Roadmap](docs/ROADMAP.md) ·
[macOS](docs/MACOS.md) · [Linux](docs/LINUX.md) · [Microsoft Store](docs/STORE.md). Several documents are in Russian.

## License

Copyright © 2026 Tez Connect authors.

Tez Connect is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License](LICENSE), version 3 or (at your option) any later version. It is distributed WITHOUT
ANY WARRANTY.

The fonts are under the SIL Open Font License 1.1 — see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). The
"Tez Connect" name and logo identify the official builds; forks should use their own name and logo.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org) (once the project is accepted; until then the Windows installers are unsigned).
Team roles, what is signed and how: [CODE_SIGNING_POLICY.md](CODE_SIGNING_POLICY.md).

## Privacy

This program sends information only as described in [PRIVACY.md](PRIVACY.md): to the Tez Connect server, to
connect computers by ID, and to tezconnect.uz, to learn about new versions (can be turned off in Settings → About).

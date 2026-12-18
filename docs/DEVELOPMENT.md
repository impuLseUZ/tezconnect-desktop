# Development guide

## Setup

See [README](../README.md#requirements). After cloning:

```powershell
npm install
npm run tauri dev
```

`npm run tauri dev` starts Vite on `http://localhost:1420` and the Rust app with hot reload of the UI.
Rust changes trigger a rebuild and restart.

## Project layout

```
src/                 React UI (see ARCHITECTURE.md)
src-tauri/
  src/               Rust core
  capabilities/      Tauri permissions for the main window
  icons/             Generated from assets/logo.svg (npx tauri icon assets/logo.svg -o src-tauri/icons)
  tauri.conf.json    Window, bundle and CSP configuration
assets/logo.svg      Source logo
docs/                Documentation
```

## Running two instances on one PC

Set `NEXDESK_PROFILE` to give an instance its own data folder (Remote ID, settings, history, logs):

```powershell
$env:NEXDESK_PROFILE = "peer-b"; npm run tauri dev
```

The second instance finds port 47800 taken and listens on 47801; both advertise themselves over mDNS, so you
can connect one to the other by ID on the same PC (the video goes over the LAN address, so the PC needs a network
connection). Profile names are 1–32 characters of `a-z`, `0-9`, `-`. An invalid value stops the app with an error instead of
writing somewhere unexpected. Data goes to `%APPDATA%\uz.tezconnect.nexdesk\profiles\<name>\`.
A built executable honours the same variable.

## Capture benchmark and diagnostics

```powershell
cd src-tauri
cargo run --release --example capture_bench -- --seconds 20 --fps 30 --quality auto
```

Options: `--monitor "\\.\DISPLAY2"`, `--fps 5..60`, `--quality auto|speed|balanced|quality`,
`--out D:\path\capture.h264` (raw Annex-B; play with `ffplay -f h264 capture.h264`). Nothing is written unless
`--out` is given. Recordings contain whatever is on screen — delete them after use.

Set `NEXDESK_FORCE_SOFTWARE_ENCODER=1` to skip hardware encoders and test the software fallback
(works for both the app and the benchmark). `RUST_LOG=debug` shows which encoder settings were rejected.

## WebRTC probe

```powershell
cd src-tauri
cargo run --release --example webrtc_probe -- --seconds 60
```

Shares this screen through the real host stack (capture → H.264 → str0m) to a page at
`http://127.0.0.1:<port>/` that answers like the app's viewer. Open it in Edge/Chrome and press Start; the console
prints per-second encoder FPS, bitrate, bandwidth estimate, round trip, loss and UDP packet counts. No approval
step and no app window are involved, so it isolates WebRTC problems from session logic.

`--file clip.h264` sends a looping Annex-B file instead of the screen (useful when the screen is locked — the lock
screen is captured as black — or to test without showing your desktop). Make one with
`ffmpeg -f lavfi -i testsrc2=size=1280x720:rate=30 -t 6 -c:v libx264 -profile:v baseline -bf 0 -g 30 -b:v 3M -f h264 clip.h264`.
`--port` fixes the page port.

## mDNS test

`cargo test -- --ignored discovery` advertises a random ID and resolves it on this machine (real multicast; skipped
by default because some CI machines have no multicast-capable interface).

## Adding a Rust command

1. Put logic in the domain module (`device/`, `storage/`, …) and unit-test it there.
2. Add a thin handler in `commands/<area>.rs` returning `AppResult<T>`.
3. Register it in `lib.rs` → `generate_handler!`.
4. Add the TS type to `src/types/index.ts` and a function to the matching `src/services/*.ts`.

## Adding UI text

All strings live in `src/locales/uz.json` (default), `ru.json` and `en.json` and are read with `t("section.key")`.
Add every new key to all three files — the i18n test fails if the key sets differ or a key resolves to nothing.

- Uzbek uses the Latin alphabet with `ʻ` (U+02BB) in *oʻ, gʻ* and `ʼ` (U+02BC) for the tutuq belgisi; the test
  rejects ASCII `'` after o/g.
- Russian plurals need `_one`, `_few`, `_many`, `_other`.
- Dates and times go through `lib/format.ts` (`formatDate`, `formatTime`, `formatDuration`). Uzbek month names
  and the 24-hour clock are built in there, because WebView ICU data may not include Uzbek.
- Errors a user can cause are returned from Rust with `AppError::invalid("someKey", "English text")`; add
  `errors.keys.someKey` to the locales. `errorMessage()` shows the translation, or the English text if missing.
- Session outcomes are `SessionEnd` variants, translated under `session.end.<kind>`. Avoid free-text messages.
- The few strings Rust shows itself (tray menu, folder picker title) are in `src-tauri/src/app/texts.rs`.

## Fonts

`src/assets/fonts/`: Inter (variable, Latin and Latin Extended subsets) and Medeo Sans (variable, Latin + Cyrillic,
regular and italic). Inter has no Cyrillic, so `html:lang(ru)` switches the body to Medeo Sans
(`styles/globals.css`). IDs always use Inter figures (`.digits`), so they look the same in every language.
Addresses and paths use the system monospace (`.tech`), which is not bundled.

## Conventions

- Rust: edition 2024, `cargo fmt`, `cargo clippy --all-targets -- -D warnings` must pass.
  No `unwrap()` outside tests; use `AppResult` and `utils::sync` for locks.
- TypeScript: strict mode with `noUncheckedIndexedAccess`; components never call `invoke` directly.
- Unimplemented features are shown with a **Coming soon** badge, never simulated.

## Logging

`tracing` writes to a daily-rotated file `nexdesk.<date>.log` (14 files kept) and to stdout in debug builds.
Override the filter with `RUST_LOG`, e.g. `$env:RUST_LOG = "debug"`. The log folder can be changed in
Settings → Logs (applies after restart).

## Autostart in development

"Launch with Windows" registers the path of the executable that is currently running. In `tauri dev` that is
the debug binary in `src-tauri/target/debug`; turn the option off before deleting the build folder.

# Development

## Prerequisites (macOS)

- macOS 14.2 or newer, Apple Silicon or Intel (the audio library, cpal, needs it; so does recording
  the Mac's audio for meeting notes).
- Xcode Command Line Tools: `xcode-select --install`
- Rust (stable): <https://rustup.rs>
- Node.js 22+ and pnpm 10: `brew install node pnpm` (or `corepack enable`)

## Commands

From `apps/desktop`:

| Command | What it does |
| ------- | ------------ |
| `pnpm install` | Install JS dependencies |
| `pnpm tauri dev` | Run the app with hot reload. Permissions are attributed to your terminal app, see [macos-permissions.md](macos-permissions.md). |
| `pnpm tauri build --bundles app` | Build `src-tauri/target/release/bundle/macos/Voca.app` |
| `pnpm check` | TypeScript, ESLint, Prettier check, Vitest |
| `pnpm format` | Format the web code |
| `pnpm build` | Production web build into `dist/` |

From `apps/desktop/src-tauri`:

| Command | What it does |
| ------- | ------------ |
| `cargo test` | Unit tests (state machine, settings, history, shortcut parsing, ...) |
| `cargo clippy --all-targets -- -D warnings` | Lint |
| `cargo fmt` | Format |

## The server

See [server.md](server.md). From `services/api`: `uv run voca-api` runs it, `uv run pytest`
tests it (with a fake Deepgram), and `uv run ruff check . && uv run ruff format --check .` lints
it.

## Where things are

| Path | Contents |
| ---- | -------- |
| `src-tauri/src/state.rs` | Dictation state machine and its tests: start here |
| `src-tauri/src/controller.rs` | Runs the state machine and carries out its effects |
| `src-tauri/src/audio.rs` | Microphone capture |
| `src-tauri/src/transcribe.rs` | Uploads recordings to the Voca server |
| `src-tauri/src/wav.rs` | Resampling to 16 kHz and WAV encoding |
| `src-tauri/src/insert.rs` | Paste into the focused app |
| `src-tauri/src/macos/` | Clipboard, keyboard events, permissions, indicator window |
| `src-tauri/src/tray.rs` | Menu-bar icon and menu |
| `src-tauri/Info.plist`, `Entitlements.plist` | Microphone usage text, menu-bar-only app, audio entitlement |
| `src/Settings.tsx`, `src/Overlay.tsx` | The two views |

## Logs

`~/Library/Logs/com.vocastt.desktop/` (Settings → "Open logs"). They record state changes and
errors, never dictated text: each shortcut press ("Shortcut pressed", and "…: ignored" with the
reason if it did nothing), the Mac going to sleep and waking up, and crashes with the place in the
code. Up to 1 MB per file, and the last three files are kept.

## CI

`.github/workflows/ci.yml` runs on pull requests and on pushes to `main`:

- **Desktop UI** (Ubuntu): `pnpm check` and `pnpm build`.
- **Server** (Ubuntu): ruff and pytest.
- **Desktop app, Rust checks** (Ubuntu): `cargo fmt --check`, clippy, `cargo test`, then
  clippy for the macOS target (`aarch64-apple-darwin`), which compiles all the macOS code
  without linking it.
- **Desktop app, macOS build** (macOS runner), only when started by hand: Actions → CI → Run
  workflow. It builds an unsigned `Voca.app` and uploads it as the `Voca-macos-unsigned`
  artifact (zipped, kept 14 days). On a private repo a macOS minute counts as ten of the free
  monthly Actions minutes, and a build takes 10–15 minutes, so it doesn't run on every change.

## Working from Linux (cloud sessions)

The app can be compiled and its tests run on Linux. Install the Tauri system packages first:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
  librsvg2-dev libasound2-dev libxdo-dev libssl-dev pkg-config build-essential clang llvm
```

Type-check the macOS build without a Mac. Dependencies are checked too; there is no linking,
and nothing runs:

```sh
rustup target add aarch64-apple-darwin
cd apps/desktop/src-tauri
CC_aarch64_apple_darwin=clang AR_aarch64_apple_darwin=llvm-ar \
  cargo clippy --target aarch64-apple-darwin --all-targets -- -D warnings
```

On Linux the app runs, but pasting and permissions are macOS-only. It's useful for checking the
UI and the state flow (e.g. under `Xvfb`). None of this verifies macOS behaviour; see
[testing-on-mac.md](testing-on-mac.md).

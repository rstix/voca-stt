# CLAUDE.md

Guidance for AI coding agents working in this repository.

## Project

Voca is push-to-talk dictation for macOS, built with Tauri 2, React/TypeScript and Rust, plus a
FastAPI server (`services/api`) that holds the Deepgram key. It's a personal MVP that will be
shared with a few friends and may become a product. The owner does not write Rust, so keep the
Rust simple, commented, and covered by tests.

Milestone status lives in `README.md` (Roadmap). Architecture and decisions are in
`docs/architecture.md`. Record new decisions there.

## Architecture rules

- The dictation logic lives in Rust (`apps/desktop/src-tauri/src`). React (`apps/desktop/src`)
  only renders state events and edits settings. Don't move logic into the web view: it is
  hidden most of the time and can be throttled.
- `state.rs` is a pure state machine (`Machine::handle(Event) -> Vec<Effect>`). Add behaviour
  there first, with unit tests. Hardware and OS work happens when `controller.rs` executes the
  effects.
- Each recording has a session id. Events from older sessions must be ignored; that is what keeps
  late and duplicate events harmless.
- All macOS FFI and AppKit code goes in `src/macos/`. Other modules call it through small
  `cfg`-gated wrappers so the crate still compiles (and its tests run) on Linux.
- Never hold an `AppState` mutex while calling a Tauri API that waits for the main thread (menus,
  tray, global-shortcut registration). The shortcut handlers (including the Fn key monitor in
  `src/macos/fn_key.rs`) run on the main thread and only read atomics. The one exception is
  `settings_update`, which serializes settings changes, so `app_state::update_settings` must
  never be called on the main thread (menu actions spawn a thread for it).
- Menu refreshes and indicator show/hide are queued on the main thread without waiting, so the
  controller (and the microphone start) is never held up by UI work.
- The recording indicator must never take keyboard focus. It is a non-focusable, non-activating
  panel shown with `orderFrontRegardless` (`src/macos/window.rs`). Otherwise ⌘V would paste into
  Voca itself.
- `src/types.ts` mirrors the Rust serde types (camelCase). Keep the two in sync.

## Privacy and security

- Never log dictated text, audio or secrets. Log phases and outcomes only (`Event::name()`,
  `controller::describe`).
- Dictation audio stays in memory and is never written to disk. The only recording kept after a
  dictation is the latest one whose transcription failed, for "Retry Last Dictation"
  (`state.rs`).
- Meeting notes are the exception: the owner agreed to the meeting's audio (the microphone and
  the Mac's own audio) being written to the app's data folder while recording (`meetings/`). It
  stays there until the person transcribes the meeting (it is deleted once the transcript is
  saved, unless they turned on "Keep meeting recordings") or deletes it. Nothing is recorded while a meeting is paused.
- No API keys in the desktop app or in git. The Deepgram key lives only on the server, in
  environment variables documented in `services/api/.env.example`.
- The server never logs or stores audio, transcripts, tokens or the Deepgram key (there's a test
  for this). It stores only SHA-256 hashes of access tokens.
- The app's access token is never sent back to the web UI, and plain `http://` is allowed only for
  localhost.

## Commands

Run from `apps/desktop`:

```sh
pnpm install
pnpm check            # tsc + eslint + prettier --check + vitest
pnpm build            # production web build
pnpm tauri dev        # run the app (macOS for real use)
pnpm tauri build --bundles app
```

Rust, from `apps/desktop/src-tauri`:

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

Type-check the macOS build from Linux. This catches most macOS compile errors without a Mac:

```sh
rustup target add aarch64-apple-darwin
CC_aarch64_apple_darwin=clang AR_aarch64_apple_darwin=llvm-ar \
  cargo clippy --target aarch64-apple-darwin --all-targets -- -D warnings
```

Building on Linux needs the Tauri system packages (see `docs/development.md`).

Server, from `services/api` (tests use a fake Deepgram; no key or network needed):

```sh
uv run pytest && uv run ruff check . && uv run ruff format --check .
uv run voca-api setup <name>     # first run: create .env with a token (asks for the Deepgram key)
uv run voca-api token <name>     # create another access token
uv run voca-api token <name> --server https://…   # …and an invite code (address + token)
uv run voca-api autostart on|off|status   # macOS: run the server at every login (launchd)
docker build -t voca-api . && scripts/container-smoke-test.sh voca-api   # the hosting image
VOCA_PROVIDER=fake VOCA_TOKENS=<name:hash> uv run voca-api   # run without a Deepgram key
```

Deepgram's hosts may be unreachable from cloud sessions; don't depend on live calls in tests.

## Being honest about verification

- Linux and CI can compile and unit-test the app. They cannot verify macOS runtime behaviour:
  permissions, focus, paste, global shortcuts, the indicator. Never claim those work unless
  someone tested them on a Mac, and list them as unverified.
- The manual test plan is `docs/testing-on-mac.md`. Update it when behaviour changes.

## Conventions

- TypeScript strict. Rust edition 2024, `cargo fmt`, clippy clean with `-D warnings`.
- Errors that reach the UI are user-facing `String`s: say what happened and what to do next.
- Keep dependencies minimal. Prefer maintained Tauri plugins and `objc2` crates over custom FFI;
  small raw FFI for stable C APIs (CoreGraphics, AX) is fine.
- Small, reviewable changes. Run the checks above before calling something done.

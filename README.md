# Voca

Push-to-talk dictation for macOS. Hold a shortcut, speak, release, and the text appears wherever
your cursor is: Slack, VS Code, browsers, mail, editors.

> **Status: Milestone 1, the skeleton of the full flow.** The whole loop is built: shortcut →
> microphone → paste into the focused app. Transcription is still a placeholder: Voca pastes a
> line like `[Voca test · EN · 3.2 s · peak -18 dBFS]` instead of your words. Real speech-to-text
> (Deepgram, through a small server) is Milestone 2.
>
> **Tested on a Mac (20 Oct 2026, CI build):** the shortcut, microphone permission and recording,
> pasting at the cursor in Slack, VS Code and Chrome without stealing focus, clipboard restore,
> and the recording indicator all work. Not checked yet: whether first words get cut off (easy
> to judge with real transcription), full-screen apps, other Spaces, multiple displays,
> Bluetooth microphones and the failure paths. See [Testing on a Mac](docs/testing-on-mac.md).

## How it works

- Menu-bar app (Tauri 2), no Dock icon.
- Hold **⌃⌥Space** (configurable) to record from the default microphone. When you release, the
  text goes onto the clipboard, Voca presses ⌘V for you in the focused app, and then puts your
  previous clipboard back.
- A small indicator near the bottom of the screen shows recording, transcribing and the result.
  It never takes keyboard focus away from the app you're typing in.
- The last 20 dictations are kept on this Mac as a backup, so a failed paste never loses text.
  You can copy them again from Settings or the menu bar. Audio is never stored.
- English, Czech and Spanish. Switch the language from the menu bar.

## Repository layout

```
apps/desktop/              Tauri app
  src/                     React UI: settings window and recording indicator (display only)
  src-tauri/src/           Rust: state machine, controller, microphone, paste, permissions, menu bar
    macos/                 all macOS-specific code
docs/                      architecture, development, permissions, manual test plan
.github/workflows/ci.yml   CI: UI checks on Linux; Rust checks and Voca.app build on macOS
```

## Quick start (on a Mac)

Prerequisites and details are in [docs/development.md](docs/development.md).

```sh
cd apps/desktop
pnpm install
pnpm tauri build --bundles app   # builds src-tauri/target/release/bundle/macos/Voca.app
```

Then follow [docs/testing-on-mac.md](docs/testing-on-mac.md).

## Docs

- [Architecture and decisions](docs/architecture.md)
- [Development](docs/development.md)
- [macOS permissions and signing](docs/macos-permissions.md)
- [Testing on a Mac](docs/testing-on-mac.md)

## Roadmap

1. **Desktop foundation, the full flow with a placeholder transcript** (this milestone).
2. **Transcription.** A FastAPI service (`services/api`) with a personal token per user, Deepgram
   Nova-3 transcribing each recording after release, and a provider interface so other speech
   services can be swapped in. The app uploads the recording on release.
3. **Polished dictation loop.** Optional streaming, onboarding, more error handling.
4. **Reliability and sharing.** Signing and notarization, deployment, sharing with friends.

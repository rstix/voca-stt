# Voca

Push-to-talk dictation for macOS. Hold a shortcut, speak, release, and the text appears wherever
your cursor is: Slack, VS Code, browsers, mail, editors.

> **Status: Milestone 3, polishing the dictation loop.** Recordings go to the Voca server
> (`services/api`), which sends them to Deepgram Nova-3 and returns the text. Run the server on
> your Mac; hosting it for friends comes later.
>
> **Tested on a Mac:** the shortcut, microphone, pasting at the cursor in Slack, VS Code and
> Chrome without stealing focus, clipboard restore and the indicator (Milestone 1). Server setup,
> Settings → Transcription, and real transcription through Deepgram, including Czech (Milestone 2).
> The first-run setup guide, including the practice dictation (Milestone 3).
> **Not yet tested on a Mac:** retrying a failed dictation, the transcription error messages,
> long dictations and the daily limit. See [Testing on a Mac](docs/testing-on-mac.md).

## How it works

- Menu-bar app (Tauri 2), no Dock icon. The first launch walks you through permissions, the
  server and a practice dictation.
- If transcription fails (say, the server isn't running), Voca keeps that recording in memory.
  Fix the problem, click where the text should go, and choose **Retry Last Dictation** in the
  menu bar. Only the latest recording is kept, and never on disk.
- Hold **⌃⌥Space** (configurable, or hold **Fn** on its own) to record from the default microphone. When you release, the
  recording is sent to your Voca server and transcribed. The text goes onto the clipboard, Voca
  presses ⌘V for you in the focused app, and then puts your previous clipboard back.
- Dictating in two languages? Set a language shortcut (Settings → Language shortcut) to switch
  between them; the menu bar then shows the current one (`EN`, `CS`).
- A small indicator near the bottom of the screen shows recording, transcribing and the result.
  It never takes keyboard focus away from the app you're typing in.
- The last 20 dictations are kept on this Mac as a backup, so a failed paste never loses text.
  You can copy them again from Settings or the menu bar. Dictation audio is never stored.
- **Meeting notes**: menu bar → **Start Meeting Notes** records until you stop it, then the
  server transcribes the whole meeting with who said what ("Speaker 1", "Speaker 2"…). Read,
  rename speakers and copy the transcript in Settings → Meetings. The recording is kept on this
  Mac only until it is transcribed. For now only the microphone is recorded, so in a call the
  others are only heard if they play through the speakers (the Mac's own audio comes next).
- English, Czech and Spanish. Switch the language from the menu bar.

## Repository layout

```
apps/desktop/              Tauri app
  src/                     React UI: settings window and recording indicator (display only)
  src-tauri/src/           Rust: state machine, controller, microphone, upload, paste, menu bar
    meetings/              meeting notes: recording to disk, FLAC, statuses, transcripts
    macos/                 all macOS-specific code
services/api/              Voca server (FastAPI): tokens, limits, Deepgram
docs/                      architecture, development, server, permissions, manual test plan
.github/workflows/ci.yml   CI: UI and server checks on Linux; Rust checks and Voca.app on macOS
```

## Quick start (on a Mac)

Prerequisites and details are in [docs/development.md](docs/development.md).

```sh
# The server (details: docs/server.md)
cd services/api
uv run voca-api setup roman      # asks for your Deepgram key (or Enter for test mode), prints your token
uv run voca-api                  # or `uv run voca-api autostart on` to start it at every login

# The app
cd apps/desktop
pnpm install
pnpm tauri build --bundles app   # builds src-tauri/target/release/bundle/macos/Voca.app
```

Then paste your token in Voca Settings → Transcription and follow
[docs/testing-on-mac.md](docs/testing-on-mac.md).

To share Voca with friends, the server runs as a container on a host with HTTPS, and each friend
gets an invite code to paste into Voca. See "Hosting it for friends" in
[docs/server.md](docs/server.md).

## Docs

- [Architecture and decisions](docs/architecture.md)
- [Development](docs/development.md)
- [The Voca server](docs/server.md)
- [macOS permissions and signing](docs/macos-permissions.md)
- [Testing on a Mac](docs/testing-on-mac.md)

## Roadmap

1. ✅ **Desktop foundation**: the full flow with a placeholder transcript.
2. ✅ **Transcription**. A FastAPI service with a token and daily limit per person,
   Deepgram Nova-3 transcribing each recording after release, and a provider interface so other
   speech services can be swapped in.
3. **Polished dictation loop** (in progress). Done: the first-run setup guide, retrying a failed
   dictation, and warming up connections while you speak (a faster first transcription).
   Later, optionally: streaming.
4. **Reliability and sharing** (in progress). Done: a container image for the server, and
   invite codes. Next: choosing a host and deploying, then signing and notarizing the app.
5. **Meeting notes** (in progress). Done: transcribing meetings with speakers on the server,
   and recording them from the microphone in the app, with a Meetings page. Next: recording the
   Mac's audio too (the other people on a call), then starting from calendar events.

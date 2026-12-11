# Architecture

## Overview

```
 ┌──────────────── Voca.app (Tauri 2) ────────────────────────────────────────┐
 │                                                                            │
 │  Global shortcut ──press/release──▶ Controller thread ──▶ State machine     │
 │  (main thread)                       │  (one event queue)   (pure, tested)  │
 │                                      │                                     │
 │                 effects: start/stop mic · transcribe · remember · paste    │
 │                                      ▼                                     │
 │   audio.rs (cpal)   transcribe.rs   app_state.rs (history)   insert.rs     │
 │   mic → memory      upload to the    last 20, local JSON     clipboard+⌘V  │
 │                     Voca server                                            │
 │                                      │                                     │
 │            status events ◀───────────┘                                     │
 │   React UI (web view): settings window, recording indicator, menu bar      │
 └────────────────────────────────────────────────────────────────────────────┘
                     │ HTTPS (or http on this Mac): 16 kHz WAV + access token
                     ▼
        Voca server (services/api, FastAPI) ──▶ Deepgram Nova-3 (the API key stays here)
```

## The dictation state machine

`apps/desktop/src-tauri/src/state.rs`

```
          press              release             text ready            pasted
  Idle ─────────▶ Recording ─────────▶ Finalizing ─────────▶ Inserting ─────────▶ Finished ─▶ Idle
   ▲                 │ tap / cancel         │ failure              │ failure    (shown briefly)
   └─────────────────┘                      └──────▶ Error ◀───────┘
```

- `Machine::handle(event) -> effects` is pure. The controller performs the effects: start or
  stop the microphone, transcribe, save to Recent, paste, schedule clearing the result.
- Each press starts a new **session id**. Events tagged with an old session (late transcripts,
  slow audio threads, stale timers, synthetic releases) are ignored. This covers the handoff's
  "duplicate shortcut events" and "late transcript events".
- Recordings shorter than 300 ms are treated as accidental taps and discarded.
- A press while busy (finalizing or inserting) is ignored. A press while a result or error is
  still on screen starts a new recording right away.
- Safety stops: a 5-minute maximum, and a stuck-key watchdog. If the shortcut's modifier keys are
  physically up but no release event arrived, recording stops after 300 ms. The watchdog only
  arms if it can see the modifiers held at the moment of the press.
- Every transition is unit-tested (`cargo test`).

## Threads

| Thread         | Does                                                               |
| -------------- | ------------------------------------------------------------------ |
| main (AppKit)  | windows, menu bar, global-shortcut callbacks (only send events)    |
| controller     | runs the state machine; one event queue, so no races               |
| audio          | owns the CoreAudio stream (it can't move between threads)         |
| short-lived    | transcription and insertion, so the controller never blocks on them |
| voca-key-tap   | the keyboard event tap for Fn + the key under Esc (`macos/fn_key.rs`) |

The controller never waits without a limit: stopping the microphone gives up after 5 seconds
(macOS's audio system can hang after the Mac wakes up), recordings nobody needs are stopped on
another thread, and a crash while handling an event starts it over at idle instead of ending the
thread.

Deadlock rule: never hold an `AppState` lock while calling a Tauri API that waits for the main
thread (menu, tray, shortcut registration). The exception is `settings_update`, which keeps
settings changes from overwriting each other; it is never taken on the main thread. UI work
(menu rebuilds, showing the indicator) is queued on the main thread without waiting, and on a
press the microphone starts before any UI is updated.

## Text insertion (`insert.rs`, `macos/pasteboard.rs`, `macos/keyboard.rs`)

1. Voca never takes focus, so the app you were typing in still has it.
2. Save every item and representation on the clipboard.
3. Put the text on the clipboard, marked `org.nspasteboard.TransientType` / `ConcealedType` so
   clipboard managers don't record it.
4. Wait (up to 800 ms) until ⌃⌥⇧⌘ are physically released. Otherwise the app would receive
   ⌘⌥V instead of ⌘V. Then post ⌘V with explicit flags through CoreGraphics.
5. After 400 ms, restore the old clipboard, but only if nothing else changed it meanwhile
   (`changeCount`).

If Accessibility isn't granted, or auto-paste is off, the text is only copied, and the indicator
says so. Every result is saved to Recent (if enabled) before pasting is attempted.

Known cost: step 2 copies every representation of what's on the clipboard. With a very large
image copied, that adds a noticeable delay and memory spike to each dictation. It's the price of
restoring the clipboard exactly.

## The recording indicator (`windows.rs`, `macos/window.rs`)

A transparent, non-focusable window that ignores the mouse, turned into a non-activating panel
(`NSPanel`) the first time it is shown. It is shown with `orderFrontRegardless` at the
screen-saver level and joins every Space and every app's full-screen Space, centred at the
bottom of the screen the pointer is on. React renders the state into it:
level meter, elapsed time and language while recording, then a spinner, then the result.

## Meeting notes (`meetings/`)

Started and stopped from the menu bar or Settings → Meetings, separately from dictation (both
can run at once).

- `recorder.rs` opens the microphone with the same code as dictation (`audio::AudioInput`), but
  every quarter second it resamples what came in to 16 kHz (`wav::Resampler`, which works on
  pieces) and appends it to `mic.pcm` in the meeting's folder. Memory use stays flat however long
  the meeting, and a crash loses at most a quarter second.
- On macOS it also records everything the Mac plays to `system.pcm`, the same way. A Core Audio
  process tap (`macos/system_audio.rs`) mixes all apps' audio, whatever it plays through; Voca
  creates a private aggregate device with the tap as its input, and cpal records from it like a
  microphone.
- The microphone starts first and decides when the meeting starts. The Mac's audio starts on a
  helper thread (the first time, macOS's permission prompt waits for an answer) and joins when
  ready, lined up by when each source first delivered sound: silence in front of it if it started
  later, its first samples dropped if it started earlier (a Bluetooth microphone can take a second
  or two). Afterwards, whichever file falls half a second behind the other (a source delivering
  nothing for a while) is filled with silence.
- Problems with the Mac's audio never stop the meeting: if it can't start, stops working or can't
  be written, the microphone goes on, and the meeting gets a note saying what happened and when.
- Pausing writes what was recorded so far and turns the devices off (`AudioInput::pause`; a device
  that can't be paused keeps delivering, and that audio is thrown away). Resuming continues both
  files from where the longer one ended, so they stay in step. The clock (`model::Clock`) leaves
  pauses out: the menu bar shows `● 12:34`, or `❚❚ 12:34` while paused, and the 4-hour limit
  counts recorded time.
- Stopping keeps the meeting as "recorded": it waits until the person clicks **Transcribe**
  (that is when it costs money) or deletes it. Transcribing runs in the background: `flac.rs` packs the recording
  into FLAC a block at a time (`flacenc`, pure Rust; about half the size, lossless), as one
  channel: the microphone with the Mac's audio mixed in. The Mac's audio is only mixed in if it
  has at least 3 seconds of sound (one notification sound isn't a call); otherwise, or if it
  can't be read, the microphone goes alone, with a note on the meeting. While packing, it notes
  for each tenth of a second whether the Mac's audio had sound (for "You", below). Then
  `transcribe::transcribe_meeting` uploads it to `/v1/meetings`. The transcript is saved as
  `transcript.json` and the recording is deleted.
- A meeting's status (`model.rs`): recording → recorded → transcribing → done, or failed (the
  recording is kept, **Transcribe** sends it again). A meeting found "recording" at startup becomes
  interrupted, one found "transcribing" becomes failed; both can be transcribed.
- One meeting records at a time. Recordings under 2 seconds are thrown away, and recording stops
  at 4 hours (the server's limit). The menu bar shows the elapsed time.
- Speakers: "Speaker N", numbered in the order they first spoke. With the Mac's audio mixed in,
  a speaker is "You" if the Mac's audio had sound for less than half of their speech
  (`model::you_speakers`): the others in a call come through the Mac, the person recording
  doesn't. The result is saved in `transcript.json` (`you`). Without the Mac's audio (an
  in-person meeting), everyone is numbered. Names given to speakers are stored per meeting.
- Meetings transcribed before the mixing (`channels: 2` in `transcript.json`) are shown as before:
  everything on channel 0 is "You", and microphone lines that repeat what the Mac said within half
  a second (80% of the words, or exactly the same for one or two words) are left out as echoes.
- Every change to a meeting's files happens under one lock (`Meetings::changes`), which is never
  held while waiting for the main thread.

## Persistence

All files live in `~/Library/Application Support/com.vocastt.desktop/`:

- `settings.json`: shortcut, language, auto-paste, restore clipboard, keep history.
- `history.json`: the last 20 dictations (text, language, time). Turning "Keep recent
  dictations" off deletes them. Dictation audio is never stored.
- `meetings/<id>/`: one folder per meeting (owner-only): `meta.json`, `transcript.json`, and
  the recording (`mic.pcm`, `system.pcm`) until the meeting is transcribed.

Logs are in `~/Library/Logs/com.vocastt.desktop/`. They contain phases and errors, never
dictated text. Shortcut presses, sleep and wake, and crashes (thread and place in the code) are
logged too, so a shortcut that "stopped working" can be traced.

## Decisions

| #  | Decision | Why |
| -- | -------- | --- |
| 1  | Tauri 2 + React + Rust (as in the handoff) | Small, native-feeling menu-bar app; Windows stays possible later. Swift would make the macOS parts easier but can't be built or checked from the Linux environment used for development. |
| 2  | Dictation logic in Rust; React is display only | The web view is usually hidden (and can be throttled), and the shortcut, mic and paste are all native anyway. It also makes the logic unit-testable. |
| 3  | Milestone 1 builds the full flow (shortcut → mic → paste a placeholder) first | The risky part of the product is macOS plumbing, not transcription. Prove it before building the backend. |
| 4  | Hold-to-talk on a key **combination** (default ⌃⌥Space) | The standard macOS hotkey API (used by the Tauri plugin) reports press and release for combinations but can't register a lone modifier (Fn, Right ⌥). ⌃Space is avoided because macOS uses it to switch keyboard layouts. |
| 5  | Mic capture with `cpal` in Rust, not `getUserMedia` | Works with the window hidden, starts immediately on the shortcut, and avoids the web view's extra permission layer. |
| 6  | Insertion through the clipboard and a synthetic ⌘V | Works in the most apps (native, Electron, browsers). The alternatives, setting text through the Accessibility API or typing characters, fail in many apps or are slow. |
| 7  | Recent dictations stored locally as a backup | The owner asked for it; a failed paste must never lose words. |
| 8  | Transcribe after release first, streaming later | One HTTP request; can retry because the audio is still in memory; only after-the-fact transcription supports Deepgram language detection. |
| 9  | A server holds the Deepgram key (FastAPI, Milestone 2) | The app will be shared with friends, so the key must not ship in the app. The server issues per-user tokens, enforces limits, and hides the provider, so providers can be swapped without app updates. Later AI cleanup belongs there too. |
| 10 | Explicit language setting (en/cs/es) with a menu-bar switch | Deepgram has no language detection for live streaming, and we couldn't confirm Czech in its mixed-language mode. Nova-3 does support Czech on its own (improved models, Aug 2026). Automatic detection for after-release transcription is worth trying in Milestone 2. |
| 11 | Bundle id `com.vocastt.desktop` | macOS ties permissions and the data folder to it. Changing it later resets both. |
| 12 | Upload 16 kHz mono 16-bit WAV, resampled in Rust (windowed sinc, precomputed per phase) | A third of the size of 48 kHz with no loss for speech recognition; no extra dependency. Silent recordings (peak under -60 dBFS, quieter than any real room) aren't uploaded; the pill points to the microphone settings instead. |
| 13 | Access token in an owner-only file, not the Keychain (for now) | Unsigned builds change identity on every rebuild, which would trigger a Keychain password prompt after each update. Move to the Keychain with Developer ID signing (Milestone 4). |
| 14 | Server: plain HTTP JSON, hashed tokens, in-memory limits, a `fake` provider | Small enough to read in one sitting. The fake provider lets the whole loop run without a Deepgram key, in tests and on a Mac. |
| 15 | `reqwest` (blocking, native TLS) in the app; `httpx2` on the server | reqwest is already in Tauri's dependency tree, and native TLS uses macOS's Security framework instead of bundled crypto. Starlette (FastAPI's base) has moved its test client to `httpx2`, the maintained fork of httpx. |
| 16 | `http://` only for localhost, and no proxies | The token must never cross a network unencrypted; a remote server needs HTTPS. The app ignores `HTTP_PROXY` and similar, which would otherwise carry a localhost request (and its token) off the Mac. |
| 17 | Retry an upload once, and only when it can't have been transcribed yet | A failed connection, or a server error marked `retryable` (Deepgram busy or unreachable). Not a bare 502/503 either: some hosting proxies send those while the server is still working on the request. Never after a timeout or a dropped answer: the first request may still be running, and would be billed twice. |
| 18 | The server reserves the recording's minutes before transcribing, measured from the bytes sent | Parallel requests can't all slip under the daily limit, and a WAV header can't under-report the length. The reservation is released if transcription fails, unless Deepgram may have billed it anyway (a timeout or a dropped connection). |
| 19 | First-run setup guide in the settings window, until `setupComplete` is set | Permissions, server and a practice dictation in one place, so friends can set Voca up without the docs. The flag lives in Rust settings; React only shows progress. The practice box is in Voca's own window, so the test dictation exercises the real paste path without switching apps. |
| 20 | Retry a failed dictation from the menu, using the recording kept in memory | A failed transcription (server down, network drop) shouldn't lose a long dictation. The state machine keeps only the latest recording, and only if transcribing it failed; a newer recording replaces it. Silent recordings aren't kept. It is never written to disk. |
| 21 | Warm up connections when the shortcut is pressed | Pressing the shortcut sends `POST /v1/warmup`, so the app's connection to the server and the server's connection to Deepgram (DNS, TCP, TLS) open while the user speaks, and stay open for a minute. Cheaper than keeping them open all the time; the server limits itself to one Deepgram request per 10 s. `DEEPGRAM_BASE_URL` allows Deepgram's EU servers. |
| 22 | The server ships as one container image, configured only by environment variables | Runs on Fly.io, Railway, Render or a VPS without changes, so the host can be chosen (or changed) later. One always-on instance, because usage limits are kept in memory. The image holds no secrets and runs as a non-root user; CI builds it and smoke-tests it with the fake provider. |
| 23 | Invite codes: `voca://connect?server=…&token=…`, pasted into the access token field | A friend pastes one thing instead of an address and a token. The app checks the address with the same rule as Settings (https, or http only for this Mac) and the token's format before saving anything, and saves the token before the address, so the old token can never go to a new server. The `voca://` form also leaves room for one-click links later. |
| 24 | Until it's shared, the server runs on the owner's Mac, started at login by launchd (`voca-api autostart on`) | Free, nothing to host, and Voca only runs on that Mac anyway. A LaunchAgent runs the checkout's `voca-api` in `services/api` (so it reads `.env` there), restarts it if it stops, and logs to `~/Library/Logs/voca-api.log`. Moving to a host later is a matter of deploying the container and pasting an invite code. |
| 25 | Holding Fn (🌐) as an alternative shortcut, through AppKit event monitors | The hotkey API can't register Fn on its own, so `macos/fn_key.rs` watches modifier changes (a global monitor for other apps, a local one for Voca's windows; both need the Accessibility permission Voca already asks for). `shortcut::FnTracker` turns them into press/release, and Fn plus another key or modifier counts as a key combination (Fn+⌫, Fn+←): `Event::ShortcutCombined` drops a recording that is under a second old, so a stray key can't throw away a dictation. macOS's own action for the 🌐 key has to be set to "Do Nothing", which the settings say. |
| 26 | Meeting notes are transcribed after the meeting, from two channels, with Deepgram telling speakers apart | The owner wanted a transcript with speakers, not live text. Recording the microphone and the computer's audio as separate channels makes "you" certain; Deepgram's `diarize` numbers the others. The server endpoint (`/v1/meetings`) takes FLAC or WAV up to 4 hours, has its own daily allowance, and checks the length a FLAC file states against its frames (each frame header says how many samples it holds), so a header can't under-report a recording to get past the daily allowance or the 4-hour cap. Usage is then settled with the length Deepgram measured. |
| 27 | A second global shortcut switches between two chosen languages, and the menu bar shows the current one | The owner dictates in English and Czech and wanted to switch without the menu. It's registered with the same plugin as the dictation shortcut; the handler only reads an atomic and switches on another thread (settings changes must not run on the main thread). Showing `EN`/`CS` next to the icon makes the current language visible before dictating. |
| 28 | Meeting audio is written to disk while recording, and deleted once transcribed | A meeting can last hours: kept in memory, it would use gigabytes and be lost in a crash. The owner agreed to meeting audio on disk. It stays in the app's data folder (readable only by the user) until the transcript is saved, so a failed upload can be sent again, and is then deleted. Uploads are FLAC: about 1 MB a minute for one channel, half of the raw size, and Deepgram takes it as is. |
| 29 | The Mac's own audio comes from a Core Audio process tap on all apps, recorded through a private aggregate device with cpal | Records the others in a call even on headphones, without a virtual audio driver to install. cpal can record an output device itself, but only when that device has no microphone; with a USB headset or AirPods it would record their microphone instead. A global tap works whatever the audio plays through, and cpal records it by the aggregate device's UID, so all capture code is shared with the microphone. macOS asks once (System Audio Recording); refused, it delivers silence, which the meeting notes detect and explain. The microphone starts first and the Mac's audio joins on its own thread, so the permission prompt never delays or fails a meeting. Echoes of the others on the microphone are removed by matching words, not by echo cancellation, so nothing changes in what is recorded (superseded by 32). |
| 30 | Fn + the key under Esc switches the language, also for the dictation being recorded | The owner noticed the wrong language only after starting to dictate. `Event::LanguageChanged` updates the recording's language in the state machine, so the transcription uses the new one and the pill shows it. AppKit monitors can't stop a key, so a CoreGraphics event tap on its own thread drops that key while Fn is held (otherwise it would type ` or § into the app), and switches on another thread. If macOS refuses the tap, the monitors still switch. The key doesn't count as a key combination with Fn, so it never cancels a dictation. |
| 31 | While dictating, mute the Mac's sound output instead of pausing what's playing | The owner asked to pause YouTube or music. Since macOS 15.4, apps can't see what is playing (the MediaRemote now-playing API is restricted), and the play/pause key is a blind toggle that would start music when nothing was playing. Muting the default output device (Core Audio, the same switch as the mute key) is public and reliable. It starts 0.3 s into a recording, so taps and Fn+⌫ don't interrupt the music, and is undone as soon as the recording ends, but only if Voca muted it. Not during meeting notes, and it can be turned off. If Voca crashes while muted, the sound stays off until the mute key is pressed. |
| 32 | Meetings are sent as one channel, the Mac's audio mixed into the microphone's; "You" is whoever spoke while the Mac was quiet | Sent as two channels, Deepgram transcribed the others twice without headphones: from the Mac, and from the microphone hearing the Mac's speakers. Removing those echoes by matching words failed on a real Czech meeting: the two copies were transcribed differently (colloquial vs standard forms, "fungujou"/"fungují") and often ran together with the person's own words in one line. Mixed, each thing said is heard once (the echo is a faint, slightly late copy, like a room's reverb), and diarization tells everyone apart. "You" comes from the audio instead: while packing, `flac.rs` notes when the Mac's audio had sound; a speaker the Mac was quiet for during most of their speech is the person recording. It also halves Deepgram's cost (it bills per channel). Speech over each other is transcribed less well than on separate channels; that is rare and was already the weak spot. |
| 33 | The dictation controller never waits without a limit, and survives a crash | The owner found the shortcut (Fn or another) doing nothing after the Mac had slept, while it kept working in Wispr Flow. Both shortcuts end up at the controller thread, and it waited for the microphone to stop with no limit (`Recorder::stop` joined the audio thread): if Core Audio hangs, every later press queues up behind it. Stopping now gives up after 5 s with a readable error, unneeded recordings are stopped on another thread, and a panic while handling an event sends the controller back to idle (session numbers keep counting, so late events are ignored). Presses, ignored presses, sleep/wake and crashes are logged, since the cause isn't confirmed yet. |
| 34 | Meetings can be paused, and are transcribed only when the person asks | The owner records meetings that sometimes turn out to have nothing worth keeping, and transcribing is what costs money (Deepgram bills per minute; recording is free). A stopped meeting stays "recorded" until **Transcribe** or **Delete**, so its audio can stay on disk longer than before (the owner's choice; the Meetings page says it's kept until then). Pausing stops the devices rather than throwing audio away, so the microphone indicator goes off and nothing is captured meanwhile. |
| 35 | The recording indicator is a non-activating panel at the screen-saver level | The owner couldn't see the indicator over full-screen apps (it was a plain window at the status level). Apple's DTS: macOS only layers another app's window over a full-screen Space if it is an `NSPanel` with `.nonactivatingPanel`, from an accessory app, at `.screenSaver` level (`.floating` and `.statusBar` sit below full-screen content), with `.canJoinAllApplications` and `.fullScreenAuxiliary`. Tauri can't create panels, so `macos/window.rs` swaps the window's class to `NSPanel` (as tauri-nspanel does), only if the panel fits in the window's memory; Tauri's window class adds just a focus flag, read by methods NSPanel replaces. No new dependency. |
| 36 | Each transcribed meeting shows what it cost, estimated by the server | The owner wanted to see what a transcript cost. Deepgram's answer to a transcription doesn't say; its management API does (per request), but that needs a key allowed to read usage and only works once Deepgram has logged the request. So the server estimates it from the length Deepgram measured, the number of channels (Deepgram bills each) and a price per minute it is configured with (`DEEPGRAM_USD_PER_MINUTE`, default $0.26 an hour: the "Rate applied" the owner's Deepgram console shows for Nova-3 "Pre-recorded", speaker labels included; the pricing table's $0.0077 a minute is for streaming). The app keeps it in `meta.json` (`costUsd`) and shows it as "≈ $0.08". |
| 37 | CI checks the Rust code on Linux; the macOS build runs only by hand | The repo is private, so GitHub Actions has a monthly allowance of free minutes, and a macOS minute counts as ten. The macOS job (Rust checks plus a 10–15 minute build) on every push used the allowance up, and GitHub stopped starting jobs. The Rust checks now run on Linux with a clippy pass for `aarch64-apple-darwin`, which catches macOS compile errors without a Mac (as in cloud sessions). The real macOS build (linking, the `.app`) runs when started by hand, and on the owner's Mac. |
| 38 | The microphone can be chosen in Settings | With Bluetooth headphones, recording from their microphone switches them to a call mode, which makes music sound worse while dictating; the owner wanted to record from the Mac's microphone instead. The choice is saved as cpal's device id (on macOS the device's UID, stable across restarts) and used for dictation and meeting notes. A chosen microphone that isn't connected falls back to the Mac's default input. |
| 39 | The recording indicator checks that its page shows the state, and reloads it if not | The owner often saw the menu bar say "recording" with no indicator on screen, after Voca had run a while. A page hidden for long can be suspended by the system or lose its web process, which leaves an empty, transparent window. After showing the window, Voca sends the state again; the page answers (`overlay_rendered`) whenever it shows one. Without an answer within 1.5 s the page is reloaded (it then reads the state itself), and the log says so. |
| 40 | A meeting's recording can be saved as a sound file, and optionally kept after transcribing | The owner wanted to listen to a meeting. "Save recording" mixes the microphone and the Mac's audio into a WAV in Downloads and, on macOS, converts it to M4A with the system's `afconvert` (no new dependency). By default the recording is still deleted once transcribed; "Keep meeting recordings" (off by default, the owner's choice) keeps it until the meeting is deleted. The meeting view also shows its ID, the name of its folder. |
| 41 | A stalled Mac-audio recording is restarted, and the gap noted | In a 105-minute meeting the others vanished after 28 minutes with nothing in the log: macOS stopped sending the Mac's audio without an error (likely after the sound output changed), and the recorder quietly filled silence. Now, when nothing at all arrives for 10 s, the Mac's audio is restarted (then after 20, 40… up to 300 s while it stays silent), continuing the same file lined up by position; once audio is back, the meeting gets a note "missing from X to Y". Logged as it happens. |

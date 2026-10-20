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
 │   mic → memory      M1: placeholder  last 20, local JSON     clipboard+⌘V  │
 │                     M2: Voca server                                        │
 │                                      │                                     │
 │            status events ◀───────────┘                                     │
 │   React UI (web view): settings window, recording indicator, menu bar      │
 └────────────────────────────────────────────────────────────────────────────┘
                     │ (Milestone 2)
                     ▼
        Voca server (FastAPI) ──▶ Deepgram Nova-3 (the API key stays on the server)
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

A transparent, non-focusable window that ignores the mouse. It is shown with
`orderFrontRegardless` at status-window level, so it floats over full-screen apps on every
Space, centred at the bottom of the screen the pointer is on. React renders the state into it:
level meter, elapsed time and language while recording, then a spinner, then the result.

## Persistence

All files live in `~/Library/Application Support/com.vocastt.desktop/`:

- `settings.json`: shortcut, language, auto-paste, restore clipboard, keep history.
- `history.json`: the last 20 dictations (text, language, time). Turning "Keep recent
  dictations" off deletes them. Audio is never stored.

Logs are in `~/Library/Logs/com.vocastt.desktop/`. They contain phases and errors, never
dictated text.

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

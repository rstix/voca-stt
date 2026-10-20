# Testing on a Mac (Milestone 1)

Milestone 1 pastes a placeholder instead of real text, e.g.
`[Voca test · EN · 3.2 s · peak -18 dBFS]`. The duration and loudness show that the shortcut, the
microphone and the paste all worked.

**First run (20 Oct 2026, CI build):** sections 2 and 3 passed for the shortcut, microphone,
pasting in Slack, VS Code and Chrome, clipboard restore and the indicator. Still to
check: full-screen apps, other Spaces, multiple displays, the language switch, Bluetooth
microphones, and everything in section 4. The log line "Microphone delivered audio N ms after
the shortcut" shows how much of the start of a recording is lost.

## 1. Get the app

Either:

- **Build it:** follow [development.md](development.md), then
  `cd apps/desktop && pnpm install && pnpm tauri build --bundles app`, and open
  `src-tauri/target/release/bundle/macos/Voca.app`. Or:
- **Download the CI build:** see "Opening an unsigned build" in
  [macos-permissions.md](macos-permissions.md).

If you used Voca builds before, reset permissions first (each unsigned build has a new identity):
`tccutil reset Accessibility com.vocastt.desktop; tccutil reset Microphone com.vocastt.desktop`

## 2. First launch

| Check | Expected |
| ----- | -------- |
| Launch Voca | A waveform icon appears in the menu bar. No Dock icon. The Settings window opens because permissions are missing. |
| Settings → Microphone → "Allow…" | The macOS prompt mentions Voca listening only while you hold the shortcut. After allowing, the row shows "Allowed". |
| Settings → Accessibility → "Allow…" | macOS offers to open System Settings, and Voca is listed under Accessibility. Turn it on. Within ~2 s the row shows "Allowed" without restarting. |
| Close the Settings window | Voca keeps running in the menu bar. |

## 3. The dictation loop

Use **⌃⌥Space** (hold Control + Option, then Space). Test in each of: **TextEdit, Notes, Slack,
VS Code, Chrome (e.g. a Google Docs page or any text field), Safari, Mail, Terminal**.

| Step | Expected |
| ---- | -------- |
| Click into a text field. Hold ⌃⌥Space and say a sentence for ~3 s | A dark pill appears near the bottom of the screen: red dot, moving level bars, timer, `EN`. The macOS orange microphone dot appears in the menu bar. The text field keeps its cursor (focus doesn't move). |
| Release | The pill shows "Transcribing…", then "Pasting…", then "✓ Pasted". The placeholder appears at the cursor with about the right duration and a peak level around -10 to -30 dBFS. |
| Check the clipboard (⌘V somewhere else) | Whatever you had copied **before** dictating (text, an image, a file) is back. The placeholder is not on the clipboard. |
| Clipboard manager (if you use Raycast, Maccy, Paste, Alfred...) | The placeholder does **not** appear in its history. |
| Tap ⌃⌥Space quickly (< 0.3 s) | Nothing is pasted; the pill disappears. |
| Hold the shortcut while switching apps with the mouse, then release | The text goes to whichever app is focused when you release. |
| Menu bar → Language → Čeština, dictate again | The pill shows `CS` and the placeholder says `CS`. |
| Menu bar → Copy Recent Dictation | Recent placeholders are listed. Clicking one copies it. |
| Dictate in full-screen apps and on another Space (desktop) | The pill appears on that screen and doesn't steal focus. |
| Multiple displays | The pill appears on the display with the mouse pointer. |

## 4. Failure paths

| Step | Expected |
| ---- | -------- |
| System Settings → Accessibility → turn Voca off, dictate | Pill: "Copied · allow Accessibility to auto-paste". ⌘V pastes the placeholder manually. |
| Settings → turn "Paste automatically" off, dictate | Pill: "Copied · press ⌘V to paste". |
| Microphone permission off, dictate | Pill shows the "Microphone access is off..." error, which clears after ~5 s. |
| Change the shortcut in Settings (click the field, press e.g. ⌥⌘D) | The new shortcut works and the old one doesn't. Pressing the shortcut while the field is recording doesn't start a dictation. |
| Pick a shortcut another app already uses | A readable error; the old shortcut keeps working. |
| Hold the shortcut, then release ⌃ and ⌥ before Space | Recording stops within about 0.3 s (stuck-key watchdog). |
| Use AirPods or another Bluetooth mic | Note whether the first words are cut off (the Bluetooth mic takes time to start). |
| Quit from the menu bar | The app exits. |

## 5. What to send back

For anything unexpected, please note:

- macOS version, Intel or Apple Silicon, keyboard layout (e.g. Czech QWERTZ).
- The app you were dictating into, and what happened versus what was expected.
- The log file: Settings → "Open logs" (`~/Library/Logs/com.vocastt.desktop/`). Logs contain
  state changes and errors, never your dictated text.

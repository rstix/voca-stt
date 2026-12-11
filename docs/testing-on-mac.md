# Testing on a Mac

Since Milestone 2, dictations go through the Voca server, so start it first (section 2).
Sections 3–5 check the app itself; section 6 checks transcription.

**Milestone 1 run (20 Oct 2026, CI build):** the shortcut, microphone, pasting in Slack,
VS Code and Chrome, clipboard restore and the indicator worked. Never checked yet: full-screen
apps, other Spaces, multiple displays, Bluetooth microphones and section 5.

**Milestone 2 run (21 Oct 2026):** `voca-api setup`, Settings → Transcription with Test
connection, test-mode dictation, and real Deepgram transcription worked. Czech came out well.
Never checked yet: the failure rows in section 6, long dictations and the daily limit. The log
showed the microphone delivering audio 57–136 ms after the shortcut, so cut-off first words
should be rare.

**Milestone 3 setup guide run (21 Oct 2026):** the whole guide in section 3 worked, including
the practice dictation landing in the box and each step's ✓.

## 1. Get the app

Either:

- **Build it:** follow [development.md](development.md), then
  `cd apps/desktop && pnpm install && pnpm tauri build --bundles app`, and open
  `src-tauri/target/release/bundle/macos/Voca.app`. Or:
- **Download the CI build:** see "Opening an unsigned build" in
  [macos-permissions.md](macos-permissions.md).

If you used Voca builds before, reset permissions first (each unsigned build has a new identity):
`tccutil reset Accessibility com.vocastt.desktop; tccutil reset Microphone com.vocastt.desktop`

## 2. Start the server

Full details are in [server.md](server.md). In a terminal:

```sh
brew install uv                  # once
cd services/api
uv run voca-api setup roman      # press Enter at the key prompt for test mode; copy the token
uv run voca-api                  # leave it running
```

Start in test mode: Voca then pastes a fixed test sentence, which tells app problems apart from
Deepgram problems. After that, set `VOCA_PROVIDER=deepgram` and `DEEPGRAM_API_KEY=…` in `.env`,
and restart the server (Ctrl+C, then `uv run voca-api`).

| Autostart (optional) | Expected |
| -------------------- | -------- |
| Stop the server (Ctrl+C), then `uv run voca-api autostart on` | "The Voca server is running at http://127.0.0.1:8787 and will start by itself at every login." Dictation works with no Terminal window open. |
| `uv run voca-api autostart on` while a server is still running in a Terminal | "A Voca server is already running…", and nothing is changed. |
| Log out and back in (or restart the Mac), then dictate | Works without starting anything. `uv run voca-api autostart status` says "on" and "answering". |
| `uv run voca-api autostart off` | The server stops; dictation fails with "Can't reach the Voca server…". |

## 3. First launch

The first launch shows a three-step setup guide instead of the settings. To see it again later,
click **Setup guide** at the bottom of Settings.

| Check | Expected |
| ----- | -------- |
| Launch Voca | A waveform icon appears in the menu bar. No Dock icon. A window opens with "Welcome to Voca" and three steps. |
| Step 1 → Microphone → "Allow…" | The macOS prompt mentions Voca listening only while you hold the shortcut or record meeting notes. After allowing, the row shows "Allowed". |
| Step 1 → Accessibility → "Allow…" | macOS offers to open System Settings, and Voca is listed under Accessibility. Turn it on. Within ~2 s the row shows "Allowed" without restarting, and step 1 gets a ✓. |
| Step 2: paste the token, **Save** | The field clears, the connection is checked by itself: "Connected as roman · 0 of 60 minutes used today", and step 2 gets a ✓. |
| Step 3: click in the box, hold ⌃⌥Space, say a sentence, release | The text is pasted into the box. "It works…" appears below it, and step 3 gets a ✓. **Done** becomes clickable. |
| Step 3: tap the shortcut briefly (under 0.3 s) | "Listening…" appears and then clears. Nothing is pasted. |
| Step 3: click in the server address field instead, then dictate | Nothing lands in the address field (focus leaves it when recording starts). |
| Open the guide with the server stopped, then start the server and click the guide window | Step 2 checks again by itself and gets its ✓. |
| Click **Done** | The window switches to the normal settings. |
| Quit and relaunch Voca | No window opens (everything is set up). |
| Settings → **Setup guide**, then quit and relaunch | The guide shows again, and step 2 checks the saved token by itself. |
| A fresh setup where you click **Skip for now** | The settings appear. They open again at launch while the token or a permission is missing. |
| Close the window | Voca keeps running in the menu bar. |

## 4. The dictation loop

Use **⌃⌥Space** (hold Control + Option, then Space). Test in each of: **TextEdit, Notes, Slack,
VS Code, Chrome (e.g. a Google Docs page or any text field), Safari, Mail, Terminal**.

| Step | Expected |
| ---- | -------- |
| Click into a text field. Hold ⌃⌥Space and say a sentence for ~3 s | A dark pill appears near the bottom of the screen: red dot, moving level bars, timer, `EN`. The macOS orange microphone dot appears in the menu bar. The text field keeps its cursor (focus doesn't move). |
| Release | The pill shows "Transcribing…", then "Pasting…", then "✓ Pasted". The text appears at the cursor. |
| Check the clipboard (⌘V somewhere else) | Whatever you had copied **before** dictating (text, an image, a file) is back. |
| Clipboard manager (if you use Raycast, Maccy, Paste, Alfred...) | The dictated text does **not** appear in its history. |
| Tap ⌃⌥Space quickly (< 0.3 s) | Nothing is pasted; the pill disappears. |
| Hold the shortcut while switching apps with the mouse, then release | The text goes to whichever app is focused when you release. |
| Menu bar → Language → Čeština, dictate again | The pill shows `CS`. |
| Settings → Language shortcut: keep English and Čeština, click **Set shortcut**, press e.g. ⌃⌥L | The menu bar shows `EN` next to the Voca icon. |
| Press ⌃⌥L, then dictate | The menu bar shows `CS`, the pill shows `CS`, and the text comes out in Czech. Press ⌃⌥L again: back to `EN`. |
| Settings → Language shortcut → **Remove** | The code disappears from the menu bar; ⌃⌥L does nothing. |
| Menu bar → Copy Recent Dictation | Recent dictations are listed. Clicking one copies it. |
| Dictate in full-screen apps (e.g. Claude, Safari or a video in full screen) and on another Space (desktop) | The pill appears on that screen, over the full-screen app, and doesn't steal focus: the text is pasted into the full-screen app, which stays full screen. |
| Multiple displays | The pill appears on the display with the mouse pointer. |

## 5. App failure paths

| Step | Expected |
| ---- | -------- |
| System Settings → Accessibility → turn Voca off, dictate | Pill: "Copied · allow Accessibility to auto-paste". ⌘V pastes the text manually. |
| Settings → turn "Paste automatically" off, dictate | Pill: "Copied · press ⌘V to paste". |
| Microphone permission off, dictate | Pill shows the "Microphone access is off..." error, which clears after ~5 s. |
| Change the shortcut in Settings (click the field, press e.g. ⌥⌘D) | The new shortcut works and the old one doesn't. Pressing the shortcut while the field is recording doesn't start a dictation. |
| Click the shortcut field, then click somewhere else in the window | The field goes back to the old shortcut, which still works. |
| Pick a shortcut another app already uses | A readable error; the old shortcut keeps working. |
| System Settings → Keyboard → "Press 🌐 key to" → Do Nothing. Then Settings → Shortcut → **Use Fn** | The field shows "Fn (🌐)". Hold Fn, speak, release: the text is pasted, as with ⌃⌥Space. ⌃⌥Space no longer dictates. |
| With Fn chosen: Fn+⌫ (forward delete) or Fn+← in a text field | Works as usual; no dictation starts (a brief pill may flash). |
| With Fn chosen: hold Fn for a few seconds of dictation and accidentally press a key | The dictation still completes. |
| With Fn chosen: hold Fn, start speaking English, press the key under Esc (` or §) while still holding Fn, keep speaking Czech, release | The pill switches from `EN` to `CS` and the menu bar too; the text comes out in Czech. No ` or § is typed into the app. |
| With Fn chosen: Fn + the key under Esc, without speaking | The language switches; nothing is typed and nothing is pasted. Press it again: back. |
| The key under Esc without Fn | Types ` (or §) as usual. |
| With Fn chosen, Accessibility turned off, relaunch Voca | A readable error asks for Accessibility; Fn does nothing until it's allowed and Fn is chosen again. |
| Click the shortcut field and press ⌃⌥Space again | Back to the key combination; Fn no longer dictates. |
| Hold the shortcut, then release ⌃ and ⌥ before Space | Recording stops within about 0.3 s (stuck-key watchdog). |
| Play music or a YouTube video, then dictate a sentence | The sound goes quiet about 0.3 s after you press the shortcut and comes back as soon as you release. The menu bar's sound icon shows muted meanwhile. |
| Same, with the Mac already muted | Stays muted after the dictation. |
| Same, while meeting notes are recording | Nothing is muted. |
| Settings → turn "Mute other sounds" off, dictate with music playing | The music keeps playing. |
| Quick tap of the shortcut with music playing | The music doesn't stop. |
| Settings → Microphone → the MacBook's microphone, with AirPods playing music; dictate | The music keeps sounding normal while you dictate (no call-quality switch), and the text comes out. Back to "Mac default": AirPods' microphone is used again. |
| Pick a microphone, unplug it, dictate | The default microphone is used; the setting shows "Not connected (uses the default)". |
| Leave Voca running for a few hours (with sleep in between), then dictate a few times | The indicator appears every time. If it doesn't, look in the log for "The recording indicator didn't show the state; reloading it". |
| Use AirPods or another Bluetooth mic | Note whether the first words are cut off (the Bluetooth mic takes time to start). |
| Leave the Mac to sleep (an hour, or close the lid), wake it, dictate | Dictation works on the first press. If it doesn't: is the Voca icon still in the menu bar, does its menu open, and what does the pill show? Send the last lines of the log (Settings → "Open logs"). |
| Quit from the menu bar | The app exits. |

## 6. Transcription (Milestone 2)

With `VOCA_PROVIDER=fake`:

| Step | Expected |
| ---- | -------- |
| Dictate in English | "This is a test transcript from Voca. (N s)" is pasted. |
| Switch to Čeština, dictate | "Zkušební přepis: příliš žluťoučký kůň úpěl ďábelské ódy." is pasted with every accent intact. |

With `VOCA_PROVIDER=deepgram` and your key:

| Step | Expected |
| ---- | -------- |
| Dictate an English sentence | Your words, punctuated and capitalized, within about a second of releasing. |
| Hold the shortcut ~2 s without speaking | Pill: "Didn't catch anything"; nothing is pasted. |
| System Settings → Sound → Input: drag the input volume to zero, dictate | Pill: "No sound from the mic. Check Voca's microphone permission and the input volume."; nothing is uploaded. Set the volume back. |
| Dictate in Czech (language: Čeština) | Czech text with diacritics. Note the quality, and whether English words mixed in come out right. |
| Start speaking the moment you press | Note whether the first word is missing. The log line "Microphone delivered audio N ms after the shortcut" says how long the mic took. |
| Long dictation (1–2 minutes) | Works; "Transcribing…" lasts a few seconds. |
| Restart the server, wait a minute, dictate a sentence; then another one a minute later | Both appear about as fast. Compare "Transcribed … in N ms" in the app's log (the first one used to take about 1.5 s longer). The server's terminal shows `POST /v1/warmup` right before each transcription. |
| Optional: set `DEEPGRAM_BASE_URL=https://api.eu.deepgram.com` in `.env`, restart, dictate in English and Czech | Same quality. Note whether "Transcribed … in N ms" gets lower. |
| Stop the server (Ctrl+C), dictate a sentence | Pill: "Can't reach the Voca server at http://127.0.0.1:8787. Is it running?" |
| Open the menu-bar menu | **Retry Last Dictation** is enabled. |
| Start the server again, click into a text field, menu bar → **Retry Last Dictation** | The pill shows "Transcribing…", and the sentence from before is pasted. Retry Last Dictation is greyed out again. |
| Stop the server, dictate (fails), start it, dictate something new | The new dictation works, and Retry Last Dictation is greyed out (only the latest recording is kept). |
| Settings → Transcription → Remove the token, dictate | Pill: "Add your access token in Voca Settings → Transcription." |
| Save a made-up token | The connection is checked by itself: "The server didn't accept this access token. Check it in Voca Settings." |
| In `services/api`: `uv run voca-api token roman --server http://127.0.0.1:8787`. Add the printed `roman:…` entry to `VOCA_TOKENS` in `.env` (comma-separated), restart the server. In Settings → Transcription, paste the invite code (`voca://…`) into the access token field, **Save** | "Connected to 127.0.0.1:8787 as roman". |
| Put a wrong `DEEPGRAM_API_KEY` in `.env`, restart the server, dictate | Pill: "The server's Deepgram API key was rejected. Check DEEPGRAM_API_KEY on the server." |
| Set `VOCA_DAILY_LIMIT_MINUTES=0.1` (6 s), restart, dictate for ~4 s, then ~4 s again | The first works. The second: "Longer than the 2 seconds of dictation you have left today. Resets at midnight UTC." (the number depends on how long the first one was). Remove the setting afterwards and restart. |

## 7. Meeting notes

Voca records your microphone and your Mac's own audio (the others in a call). For a quick test
without a call, play a video or podcast with people talking. A stopped meeting is only
transcribed when you click **Transcribe** in Settings → Meetings; the steps below assume you do.

| Step | Expected |
| ---- | -------- |
| Menu bar → **Start Meeting Notes (English)** (the first time) | Recording starts right away (the clock runs), and macOS asks whether Voca may record your Mac's audio ("…so the other people in a call are in the transcript"). Take a few seconds, then allow it. |
| After allowing | The icon turns to the recording icon, and `● 0:01` starts counting next to it. The orange microphone dot appears (and a purple one for audio recording, if macOS shows it). The menu now says **Stop Meeting Notes**. |
| Menu bar → **Pause Meeting Notes** | The clock shows `❚❚ 0:12` and stops counting; the icon goes back to normal and the orange microphone dot goes away. The menu says **Resume Meeting Notes**. |
| Say something while paused, then **Resume Meeting Notes** | The clock counts on from where it stopped (`● 0:13`), and the orange dot is back. Later, the transcript has nothing of what you said while paused. |
| Settings → Meetings while recording: **Pause**, **Resume** | Same as from the menu bar; the row says "Paused · 0:12" / "Recording · 0:13". |
| With headphones on: play a video with people talking, and say a few sentences yourself. Menu bar → **Stop Meeting Notes** | The clock disappears. The meeting is listed as "Not transcribed yet", with **Transcribe** and **Delete**: nothing is sent yet. |
| Click **Transcribe** | "Transcribing…" (the menu shows "Meeting Notes… (transcribing)"), then the meeting can be opened. The list and the meeting show what it cost, e.g. "≈ $0.08" for a 20-minute meeting (Deepgram's usage page in its console has the exact amount). |
| Record another short meeting, stop it, click **Delete** twice | It disappears without being transcribed (nothing was sent to the server). |
| Menu bar → **Meeting Notes…** | The window opens on the Meetings tab. The meeting is listed with its date, length and `EN`. |
| Click it (or **Open**) | Your sentences as **You**; the video's people as "Speaker 1", "Speaker 2"…, with times, in paragraphs. Note how well the speakers are told apart. |
| The same through the Mac's speakers (no headphones) | The video's words appear once, as Speaker N, not a second time as You. Note any that still show up twice, any of your own words that are missing, and any of your lines shown as Speaker N (or the video's as You). |
| A real Czech call without headphones (the case that went wrong before) | No line appears twice; "ten" is written as a word, never "10". |
| On headphones, answer the video with a short "Yes." or "Okay." right after someone says it | Your short reply is kept, as You. |
| Speak with AirPods as the microphone (they take a moment to start) while a video plays | The times of your lines and the others' lines match what happened (lines in the right order). |
| A real call (Zoom, Meet, Teams) on headphones | The others are Speaker N, you are You. |
| A USB headset or AirPods as both microphone and output | Same as above: the others come from the Mac's audio, not the headset's microphone. |
| Switch the output (connect AirPods, plug in headphones) in the middle of a call, keep talking for a few minutes | The others are in the transcript before and after. If the log says "restarting it", the meeting has a note "missing from … to …" and the others are back after it. |
| Switch the output (say, plug in headphones) in the middle of a meeting | The recording goes on and the others are still heard after the switch. |
| System Settings → Privacy & Security → Screen & System Audio Recording → turn Voca off under "System Audio Recording Only", record a short meeting with a video playing | The meeting is transcribed from the microphone alone, with the note "Your Mac's audio was silent… If this was a call, allow Voca…". |
| In-person meeting: nothing playing on the Mac | Everyone is "Speaker N" (from the microphone), with the note "Your Mac's audio was silent…". |
| In-person meeting with one notification sound in the middle | Still everyone as "Speaker N", nobody as "You". |
| Type a name for Speaker 1, press Enter | The transcript shows the name. Clear the field and press Enter: back to "Speaker 1". |
| **Copy transcript**, paste into Notes | Lines like `[0:05] Anna: …`, a blank line between speakers. |
| Dictate with the shortcut while a meeting is recording | Dictation works as usual, and the meeting keeps recording. |
| Settings → Meetings → **Start recording**, wait a second, **Stop** | Nothing is listed (recordings under 2 seconds are thrown away). |
| Start a meeting, then quit Voca from the menu bar. Relaunch, open Meetings | The meeting shows "Interrupted: Voca quit while recording", with **Transcribe**. Clicking it transcribes what was recorded. |
| Stop the server, record a short meeting, click **Transcribe** | It shows "Not transcribed" and "Can't reach the Voca server…". Start the server, click **Transcribe**: it works. |
| **Delete** on a meeting (click twice) | It disappears. Its folder in `~/Library/Application Support/com.vocastt.desktop/meetings/` is gone. |
| After a meeting is transcribed, look in its folder | `meta.json` and `transcript.json` only: the recordings (`mic.pcm`, `system.pcm`) are deleted. |
| Microphone permission off, **Start Meeting Notes** | The window opens on Meetings with "Microphone access is off…". |
| Czech meeting: switch the language to Čeština first | The menu item says "(Čeština)", and the transcript is in Czech. |
| Open a meeting transcribed with an older build | It shows as before (You, Speaker N). |

## 8. What to send back

For anything unexpected, please note:

- macOS version, Intel or Apple Silicon, keyboard layout (e.g. Czech QWERTZ).
- The app you were dictating into, and what happened versus what was expected.
- The app's log file: Settings → "Open logs" (`~/Library/Logs/com.vocastt.desktop/`), and the
  server's terminal output. Neither contains your dictated text or your token.

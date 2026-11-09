# macOS permissions and signing

## What Voca needs

| Permission | Why | Without it |
| ---------- | --- | ---------- |
| **Microphone** | Record while the shortcut is held | Recording fails with "Microphone access is off" (macOS may also just deliver silence; the pill then says "No sound from the mic…" and points to the permission and input volume) |
| **Accessibility** | Press ⌘V in other apps | Text is copied to the clipboard instead, and the indicator says so |
| **System Audio Recording** (meeting notes only) | Record the Mac's own audio: the other people in a call | macOS gives Voca silence instead. The meeting is transcribed from the microphone alone, with a note pointing to System Settings → Privacy & Security → Screen & System Audio Recording |

Voca does **not** need Input Monitoring or Screen Recording (System Audio Recording is the "only
audio" part of that settings page). The global shortcut uses the standard macOS hotkey API, which
doesn't require a permission. With Fn as the shortcut, Accessibility also lets Voca watch the Fn
key and keep Fn + the key under Esc from typing a character (a keyboard event tap). Muting the
sound while dictating needs no permission.

macOS asks for System Audio Recording the first time a meeting starts. There is no public API to
check it beforehand, so it doesn't appear in Settings → Permissions; a meeting whose Mac audio was
silent gets the note instead.

Settings → Permissions shows both permissions, with buttons that open the system prompt or the
right page in System Settings. Accessibility changes don't notify apps, so the window checks
again every 2 seconds while something is missing.

## Bundle configuration

- `apps/desktop/src-tauri/Info.plist` (merged by Tauri into the app bundle)
  - `NSMicrophoneUsageDescription`: the text shown in the microphone prompt. Without it, macOS
    terminates the app on first microphone access.
  - `NSAudioCaptureUsageDescription`: the text shown when meeting notes first record the Mac's
    audio (a Core Audio process tap, macOS 14.2 and later).
  - `LSUIElement = true`: menu-bar app, no Dock icon. The app also sets the "accessory"
    activation policy at runtime, which covers `pnpm tauri dev`.
- `apps/desktop/src-tauri/Entitlements.plist`
  - `com.apple.security.device.audio-input`: required once the app is signed with the hardened
    runtime (Developer ID builds). Without it the microphone silently records nothing.
- The app is **not sandboxed**. Posting keyboard events to other apps is not allowed for
  sandboxed apps, which rules out the Mac App Store. Distribution is a direct download.

## Permissions and code signing (read this before testing)

macOS remembers permissions per **code signature**:

- **Unsigned or ad-hoc-signed builds** (CI artifacts, default local builds) get a new identity on
  every build. After installing a new build, the Accessibility switch may still look on but no
  longer apply. Fix: System Settings → Privacy & Security → Accessibility, select Voca, remove it
  (−), then add or allow it again. Or reset from Terminal:

  ```sh
  tccutil reset Accessibility com.vocastt.desktop
  tccutil reset Microphone com.vocastt.desktop
  ```

- **`pnpm tauri dev`** runs an unbundled binary, so macOS attributes the permissions to the app
  that launched it (Terminal, iTerm, VS Code...). Grant Microphone and Accessibility to that app.
  The microphone prompt will name the terminal, not Voca.

- **Stable identity for local builds** (recommended once you rebuild often): sign with the same
  certificate every time so permissions survive rebuilds. Either:
  - an "Apple Development" certificate (free with an Apple ID in Xcode → Settings → Accounts), or
  - a self-signed code-signing certificate (Keychain Access → Certificate Assistant → Create a
    Certificate → Type: Code Signing),

  then build with `APPLE_SIGNING_IDENTITY="<certificate name>" pnpm tauri build --bundles app`.

## Opening an unsigned build (CI artifact)

1. Start a build: GitHub → Actions → CI → Run workflow (on `main`). When it's done, download
   `Voca-macos-unsigned` from that run and unzip it twice (GitHub zips the zip).
2. Move `Voca.app` to `/Applications`.
3. Remove the download quarantine flag: `xattr -dr com.apple.quarantine /Applications/Voca.app`.
   Without this step macOS says **"“Voca” is damaged and can't be opened"**. The app isn't
   damaged: that's how macOS treats a downloaded app that isn't signed with a Developer ID.

## Sharing with friends (later)

For friends, an Apple Developer Program membership ($99/year) is strongly recommended: a
Developer ID certificate plus notarization lets the app open without warnings, and keeps its
permissions across updates. Tauri can sign and notarize during `tauri build` when the
`APPLE_*` environment variables are set. That's planned for Milestone 4.

## Known limits

- **Secure Input:** while a password field is focused, or when a terminal's "Secure Keyboard
  Entry" or some password managers are on, macOS can block global shortcuts and synthetic
  keystrokes. The stuck-key watchdog and the 5-minute cap stop a recording whose release was
  missed.
- **Keyboard layouts:** ⌘V is sent as the key in the "V" position of the US layout. That's
  correct for QWERTY and QWERTZ (Czech), but not for layouts like Dvorak.

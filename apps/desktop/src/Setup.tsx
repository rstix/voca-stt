// The first-run setup guide: permissions, the server, and a practice dictation. The settings
// window shows it instead of the settings until it is finished or skipped (`setupComplete`).

import { useRef, useState } from "react";

import { useVocaEvent } from "./api";
import {
  AppMark,
  LanguageSelect,
  PermissionRows,
  Row,
  Section,
} from "./components";
import {
  describeAttempt,
  nextAttempt,
  permissionsDone,
  type Attempt,
} from "./setupProgress";
import { formatAccelerator, shortcutDescription } from "./shortcut";
import { ShortcutField } from "./ShortcutField";
import { TranscriptionSettings } from "./TranscriptionSettings";
import type { Settings, Snapshot } from "./types";

interface Props {
  snapshot: Snapshot;
  error: string | null;
  save: (changes: Partial<Settings>) => Promise<boolean>;
  run: (action: Promise<unknown>) => void;
  /** Finish or skip the guide. */
  onFinish: () => void;
  onAccessTokenChange: (hasAccessToken: boolean) => void;
}

export function Setup({
  snapshot,
  error,
  save,
  run,
  onFinish,
  onAccessTokenChange,
}: Props) {
  const { settings, permissions } = snapshot;
  const [connected, setConnected] = useState(false);
  const [attempt, setAttempt] = useState<Attempt | null>(null);
  const [dictated, setDictated] = useState(false);
  const practiceBox = useRef<HTMLTextAreaElement>(null);

  useVocaEvent("voca://state", (status) => {
    if (status.phase === "recording") {
      // Voca pastes into whatever has focus. In this window that should be the practice box,
      // never the server address or token field.
      const focused = document.activeElement;
      if (focused instanceof HTMLElement && focused !== practiceBox.current) {
        focused.blur();
      }
    }
    setAttempt((previous) => nextAttempt(previous, status));
    if (describeAttempt(status)?.tone === "ok") setDictated(true);
  });

  const steps = {
    permissions: permissionsDone(permissions),
    server: snapshot.hasAccessToken && connected,
    tryIt: dictated,
  };
  const allDone = steps.permissions && steps.server && steps.tryIt;
  const shortcut = formatAccelerator(settings.shortcut);

  return (
    <main className="settings">
      <header className="header">
        <AppMark />
        <div>
          <h1>Welcome to Voca</h1>
          <p className="subtle">
            Three steps, then hold <kbd>{shortcut}</kbd> to dictate into any
            app.
          </p>
        </div>
      </header>

      {snapshot.platform !== "macos" && (
        <p className="banner">
          Permissions and pasting are macOS-only. On {snapshot.platform} the
          practice dictation ends with an error instead of pasting.
        </p>
      )}
      {snapshot.shortcutError && (
        <p className="banner banner-error">{snapshot.shortcutError}</p>
      )}
      {error && <p className="banner banner-error">{error}</p>}

      <Section title="1. Permissions" done={steps.permissions}>
        <PermissionRows
          permissions={permissions}
          run={run}
          microphone="Voca listens only while you hold the shortcut or record a meeting."
          accessibility="Lets Voca paste for you. Turn Voca on in System Settings, then come back here."
        />
      </Section>

      <Section title="2. Your Voca server" done={steps.server}>
        <p className="card-note">
          Got an invite code? Paste it as the access token: it fills in the
          address too. Voca checks the connection when you save it.
        </p>
        <TranscriptionSettings
          serverUrl={settings.serverUrl}
          hasAccessToken={snapshot.hasAccessToken}
          onSaveServerUrl={(serverUrl) => save({ serverUrl })}
          onAccessTokenChange={onAccessTokenChange}
          onConnectionChange={setConnected}
          checkOnOpen
        />
      </Section>

      <Section title="3. Try it" done={steps.tryIt}>
        <Row
          label="Shortcut"
          description={shortcutDescription(settings.shortcut)}
        >
          <ShortcutField
            value={settings.shortcut}
            onChange={(shortcut) => save({ shortcut })}
            allowFn={snapshot.platform === "macos"}
          />
        </Row>
        <Row label="Language" description="Also switchable from the menu bar.">
          <LanguageSelect
            value={settings.language}
            onChange={(language) => void save({ language })}
          />
        </Row>
        <div className="practice">
          <p>
            Click in the box, hold <kbd>{shortcut}</kbd>, say a sentence, and
            release.
          </p>
          <textarea
            ref={practiceBox}
            className="practice-box"
            rows={3}
            placeholder="Your words appear here."
            spellCheck={false}
          />
          {attempt && (
            <p className={`attempt attempt-${attempt.tone}`}>{attempt.text}</p>
          )}
        </div>
      </Section>

      <div className="setup-actions">
        {!allDone && (
          <button type="button" className="link" onClick={onFinish}>
            Skip for now
          </button>
        )}
        <button
          type="button"
          className="primary"
          disabled={!allDone}
          onClick={onFinish}
        >
          Done
        </button>
      </div>
    </main>
  );
}

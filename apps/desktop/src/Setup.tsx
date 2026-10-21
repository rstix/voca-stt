// The first-run setup guide: permissions, the server, and a practice dictation. The settings
// window shows it instead of the settings until it is finished or skipped (`setupComplete`).

import { useState } from "react";

import { api, useVocaEvent } from "./api";
import {
  AppMark,
  LanguageSelect,
  PermissionRow,
  Row,
  Section,
} from "./components";
import {
  describeAttempt,
  permissionsDone,
  type Attempt,
} from "./setupProgress";
import { formatAccelerator } from "./shortcut";
import { TranscriptionSettings } from "./TranscriptionSettings";
import type { Settings, Snapshot } from "./types";

interface Props {
  snapshot: Snapshot;
  error: string | null;
  save: (changes: Partial<Settings>) => Promise<boolean>;
  run: (action: Promise<unknown>) => void;
  onAccessTokenChange: (hasAccessToken: boolean) => void;
}

export function Setup({
  snapshot,
  error,
  save,
  run,
  onAccessTokenChange,
}: Props) {
  const { settings, permissions } = snapshot;
  const [connected, setConnected] = useState(false);
  const [attempt, setAttempt] = useState<Attempt | null>(null);
  const [dictated, setDictated] = useState(false);

  useVocaEvent("voca://state", (status) => {
    const next = describeAttempt(status);
    if (!next) return;
    setAttempt(next);
    if (next.tone === "ok") setDictated(true);
  });

  const steps = {
    permissions: permissionsDone(permissions),
    server: snapshot.hasAccessToken && connected,
    tryIt: dictated,
  };
  const allDone = steps.permissions && steps.server && steps.tryIt;
  const shortcut = formatAccelerator(settings.shortcut);
  const finish = () => void save({ setupComplete: true });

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
        <PermissionRow
          name="Microphone"
          description="Voca listens only while you hold the shortcut."
          state={permissions.microphone}
          onRequest={() => run(api.requestMicrophoneAccess())}
          onOpenSettings={() => run(api.openPrivacySettings("microphone"))}
        />
        <PermissionRow
          name="Accessibility"
          description="Lets Voca paste for you. Turn Voca on in System Settings, then come back here."
          state={permissions.accessibility}
          onRequest={() => run(api.requestAccessibilityAccess())}
          onOpenSettings={() => run(api.openPrivacySettings("accessibility"))}
        />
      </Section>

      <Section title="2. Your Voca server" done={steps.server}>
        <p className="card-note">
          Using someone else&apos;s server? Ask them for its address and an
          access token. Voca checks the connection when you save the token.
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
          <button type="button" className="link" onClick={finish}>
            Skip for now
          </button>
        )}
        <button
          type="button"
          className="primary"
          disabled={!allDone}
          onClick={finish}
        >
          Done
        </button>
      </div>
    </main>
  );
}

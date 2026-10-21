// The settings window: permissions, shortcut, language, paste behaviour and recent dictations.

import { useEffect, useState, type ReactNode } from "react";

import { api, errorMessage, useVocaEvent } from "./api";
import { ShortcutField } from "./ShortcutField";
import { TranscriptionSettings } from "./TranscriptionSettings";
import { formatAccelerator } from "./shortcut";
import {
  LANGUAGES,
  type HistoryEntry,
  type Language,
  type PermissionState,
  type Settings as SettingsData,
  type Snapshot,
  type Status,
} from "./types";
import "./settings.css";

const STATUS_LABEL: Record<Status["phase"], string> = {
  idle: "Ready",
  recording: "Recording",
  finalizing: "Transcribing",
  inserting: "Pasting",
  finished: "Ready",
  error: "Error",
};

function allGranted(snapshot: Snapshot): boolean {
  return [snapshot.permissions.microphone, snapshot.permissions.accessibility]
    .map((state) => state === "granted" || state === "unsupported")
    .every(Boolean);
}

export function Settings() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api
      .getSnapshot()
      .then(setSnapshot)
      .catch((reason: unknown) => setError(errorMessage(reason)));
  }, []);

  const patch = (changes: Partial<Snapshot>) =>
    setSnapshot((current) => current && { ...current, ...changes });

  useVocaEvent("voca://state", (status) => patch({ status }));
  useVocaEvent("voca://settings", (settings) => patch({ settings }));
  useVocaEvent("voca://history", (history) => patch({ history }));
  useVocaEvent("voca://permissions", (permissions) => patch({ permissions }));

  // Permission changes made in System Settings don't notify apps, so poll while any is missing.
  const waitingForPermissions = snapshot !== null && !allGranted(snapshot);
  useEffect(() => {
    if (!waitingForPermissions) return;
    const timer = setInterval(() => {
      api
        .getPermissions()
        .then((permissions) =>
          setSnapshot((current) => current && { ...current, permissions }),
        )
        .catch(() => undefined);
    }, 2000);
    return () => clearInterval(timer);
  }, [waitingForPermissions]);

  if (!snapshot) {
    return (
      <main className="settings">
        {error ? <p className="banner banner-error">{error}</p> : null}
      </main>
    );
  }

  const { settings, permissions, history, status } = snapshot;
  const isMac = snapshot.platform === "macos";

  // The saved settings arrive through the "voca://settings" event, in the order Rust applied
  // them, so the command's own reply isn't used (replies can arrive out of order).
  const save = async (changes: Partial<SettingsData>): Promise<boolean> => {
    try {
      await api.updateSettings(changes);
      if (changes.shortcut) patch({ shortcutError: null });
      setError(null);
      return true;
    } catch (reason) {
      setError(errorMessage(reason));
      return false;
    }
  };

  const run = (action: Promise<unknown>) =>
    action.catch((reason: unknown) => setError(errorMessage(reason)));

  return (
    <main className="settings">
      <header className="header">
        <AppMark />
        <div>
          <h1>Voca</h1>
          <p className="subtle">
            Hold <kbd>{formatAccelerator(settings.shortcut)}</kbd>, speak,
            release. Text appears where your cursor is.
          </p>
        </div>
        <span className={`status-chip status-${status.phase}`}>
          {STATUS_LABEL[status.phase]}
        </span>
      </header>

      {!isMac && (
        <p className="banner">
          Pasting and permissions are macOS-only. On {snapshot.platform} you can
          check the UI and recording, but not insertion.
        </p>
      )}
      {snapshot.shortcutError && (
        <p className="banner banner-error">{snapshot.shortcutError}</p>
      )}
      {error && <p className="banner banner-error">{error}</p>}

      <Section title="Permissions">
        <PermissionRow
          name="Microphone"
          description="To hear you while the shortcut is held."
          state={permissions.microphone}
          onRequest={() => run(api.requestMicrophoneAccess())}
          onOpenSettings={() => run(api.openPrivacySettings("microphone"))}
        />
        <PermissionRow
          name="Accessibility"
          description="To paste into other apps. Without it, text is copied instead."
          state={permissions.accessibility}
          onRequest={() => run(api.requestAccessibilityAccess())}
          onOpenSettings={() => run(api.openPrivacySettings("accessibility"))}
        />
      </Section>

      <Section title="Dictation">
        <Row label="Shortcut" description="Hold to record, release to insert.">
          <ShortcutField
            value={settings.shortcut}
            onChange={(shortcut) => save({ shortcut })}
          />
        </Row>
        <Row label="Language" description="Also switchable from the menu bar.">
          <select
            value={settings.language}
            onChange={(event) =>
              void save({ language: event.target.value as Language })
            }
          >
            {LANGUAGES.map((language) => (
              <option key={language.code} value={language.code}>
                {language.name}
              </option>
            ))}
          </select>
        </Row>
      </Section>

      <Section title="Transcription">
        <TranscriptionSettings
          serverUrl={settings.serverUrl}
          hasAccessToken={snapshot.hasAccessToken}
          onSaveServerUrl={(serverUrl) => save({ serverUrl })}
          onAccessTokenChange={(hasAccessToken) => patch({ hasAccessToken })}
        />
      </Section>

      <Section title="Inserting text">
        <Row
          label="Paste automatically"
          description="Off: text is only copied, and you paste it yourself."
        >
          <Toggle
            checked={settings.autoPaste}
            onChange={(autoPaste) => void save({ autoPaste })}
          />
        </Row>
        <Row
          label="Restore clipboard"
          description="Put back what was on the clipboard after pasting."
        >
          <Toggle
            checked={settings.restoreClipboard}
            disabled={!settings.autoPaste}
            onChange={(restoreClipboard) => void save({ restoreClipboard })}
          />
        </Row>
      </Section>

      <Section title="Recent dictations">
        <Row
          label="Keep recent dictations"
          description="The last 20, stored on this Mac only, so nothing is lost if pasting fails."
        >
          <Toggle
            checked={settings.keepHistory}
            onChange={(keepHistory) => void save({ keepHistory })}
          />
        </Row>
        {settings.keepHistory && (
          <RecentList
            entries={history}
            onCopy={(id) => run(api.copyHistoryEntry(id))}
            onClear={() => run(api.clearHistory())}
          />
        )}
      </Section>

      <footer className="footer">
        <span>Voca {snapshot.version}</span>
        <button
          type="button"
          className="link"
          onClick={() => run(api.openLogsFolder())}
        >
          Open logs
        </button>
      </footer>
    </main>
  );
}

function AppMark() {
  return (
    <svg className="app-mark" viewBox="0 0 40 40" aria-hidden>
      <rect width="40" height="40" rx="10" fill="url(#mark-gradient)" />
      <defs>
        <linearGradient id="mark-gradient" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#4f46e5" />
          <stop offset="1" stopColor="#9333ea" />
        </linearGradient>
      </defs>
      {[
        [11, 7],
        [15.5, 12],
        [20, 18],
        [24.5, 12],
        [29, 7],
      ].map(([x, h]) => (
        <rect
          key={x}
          x={(x ?? 0) - 1.5}
          y={20 - (h ?? 0) / 2}
          width="3"
          height={h}
          rx="1.5"
          fill="#fff"
        />
      ))}
    </svg>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="section">
      <h2>{title}</h2>
      <div className="card">{children}</div>
    </section>
  );
}

function Row({
  label,
  description,
  children,
}: {
  label: string;
  description?: string;
  children: ReactNode;
}) {
  return (
    <div className="row">
      <div className="row-text">
        <span className="row-label">{label}</span>
        {description && <span className="row-description">{description}</span>}
      </div>
      <div className="row-control">{children}</div>
    </div>
  );
}

function Toggle({
  checked,
  disabled,
  onChange,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <input
      type="checkbox"
      role="switch"
      className="switch"
      checked={checked}
      disabled={disabled}
      onChange={(event) => onChange(event.target.checked)}
    />
  );
}

const PERMISSION_LABEL: Record<PermissionState, string> = {
  granted: "Allowed",
  denied: "Not allowed",
  restricted: "Blocked by your organisation",
  notDetermined: "Not asked yet",
  unsupported: "Not needed here",
};

function PermissionRow({
  name,
  description,
  state,
  onRequest,
  onOpenSettings,
}: {
  name: string;
  description: string;
  state: PermissionState;
  onRequest: () => void;
  onOpenSettings: () => void;
}) {
  const ok = state === "granted" || state === "unsupported";
  return (
    <Row label={name} description={description}>
      <span className={`pill-label ${ok ? "is-ok" : "is-missing"}`}>
        {PERMISSION_LABEL[state]}
      </span>
      {state === "notDetermined" && (
        <button type="button" onClick={onRequest}>
          Allow…
        </button>
      )}
      {state === "denied" && name === "Accessibility" && (
        <button type="button" onClick={onRequest}>
          Allow…
        </button>
      )}
      {(state === "denied" || state === "restricted") && (
        <button type="button" onClick={onOpenSettings}>
          Open Settings
        </button>
      )}
    </Row>
  );
}

function RecentList({
  entries,
  onCopy,
  onClear,
}: {
  entries: HistoryEntry[];
  onCopy: (id: number) => void;
  onClear: () => void;
}) {
  const [copiedId, setCopiedId] = useState<number | null>(null);

  useEffect(() => {
    if (copiedId === null) return;
    const timer = setTimeout(() => setCopiedId(null), 1500);
    return () => clearTimeout(timer);
  }, [copiedId]);

  if (entries.length === 0) {
    return <p className="empty">Your dictations will show up here.</p>;
  }
  return (
    <>
      <ul className="recent">
        {entries.map((entry) => (
          <li key={entry.id}>
            <div className="recent-meta">
              <span>{formatTime(entry.createdAtMs)}</span>
              <span className="language-tag">
                {entry.language.toUpperCase()}
              </span>
            </div>
            <p className="recent-text">{entry.text}</p>
            <button
              type="button"
              onClick={() => {
                onCopy(entry.id);
                setCopiedId(entry.id);
              }}
            >
              {copiedId === entry.id ? "Copied" : "Copy"}
            </button>
          </li>
        ))}
      </ul>
      <div className="recent-actions">
        <button type="button" className="link danger" onClick={onClear}>
          Clear recent dictations
        </button>
      </div>
    </>
  );
}

function formatTime(ms: number): string {
  const date = new Date(ms);
  const sameDay = date.toDateString() === new Date().toDateString();
  return sameDay
    ? date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : date.toLocaleString([], {
        day: "numeric",
        month: "short",
        hour: "2-digit",
        minute: "2-digit",
      });
}

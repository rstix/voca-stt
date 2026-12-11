// The settings window: permissions, shortcut, language, paste behaviour and recent dictations,
// and the Meetings page.

import { useEffect, useState } from "react";

import { api, errorMessage, useVocaEvent, type Page } from "./api";
import {
  AppMark,
  LanguageSelect,
  PermissionRows,
  Row,
  Section,
  Toggle,
} from "./components";
import { Meetings } from "./Meetings";
import { Setup } from "./Setup";
import { permissionsDone } from "./setupProgress";
import { ShortcutField } from "./ShortcutField";
import { TranscriptionSettings } from "./TranscriptionSettings";
import { FN, formatAccelerator, shortcutDescription } from "./shortcut";
import {
  LANGUAGES,
  type HistoryEntry,
  type Language,
  type Microphone,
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

export function Settings() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [page, setPage] = useState<Page>("settings");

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
  useVocaEvent("voca://navigate", setPage);

  // Permission changes made in System Settings don't notify apps, so poll while any is missing.
  const waitingForPermissions =
    snapshot !== null && !permissionsDone(snapshot.permissions);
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

  const { settings, status } = snapshot;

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

  if (!settings.setupComplete) {
    return (
      <Setup
        snapshot={snapshot}
        error={error}
        save={save}
        run={run}
        // Not `save`: it clears the error banner, which may be explaining why an address typed
        // just before clicking Done or Skip wasn't saved. The banner stays on the settings.
        onFinish={() => run(api.updateSettings({ setupComplete: true }))}
        onAccessTokenChange={(hasAccessToken) => patch({ hasAccessToken })}
      />
    );
  }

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

      <nav className="tabs" aria-label="Pages">
        {(["settings", "meetings"] as const).map((name) => (
          <button
            key={name}
            type="button"
            className={page === name ? "tab is-current" : "tab"}
            aria-current={page === name ? "page" : undefined}
            onClick={() => setPage(name)}
          >
            {name === "settings" ? "Settings" : "Meetings"}
          </button>
        ))}
      </nav>

      {page === "meetings" ? (
        <Meetings
          language={settings.language}
          onLanguageChange={(language) => void save({ language })}
        />
      ) : (
        <SettingsPage
          snapshot={snapshot}
          error={error}
          save={save}
          run={run}
          patch={patch}
        />
      )}

      <footer className="footer">
        <span>Voca {snapshot.version}</span>
        <span className="footer-links">
          <button
            type="button"
            className="link"
            onClick={() => void save({ setupComplete: false })}
          >
            Setup guide
          </button>
          <button
            type="button"
            className="link"
            onClick={() => run(api.openLogsFolder())}
          >
            Open logs
          </button>
        </span>
      </footer>
    </main>
  );
}

/** The microphones connected now, read again whenever the list is opened. */
function MicrophoneSelect({
  value,
  onChange,
}: {
  value: string;
  onChange: (id: string) => void;
}) {
  const [microphones, setMicrophones] = useState<Microphone[]>([]);
  const refresh = () => {
    api
      .listMicrophones()
      .then(setMicrophones)
      .catch(() => undefined);
  };
  useEffect(refresh, []);
  const missing = value !== "" && !microphones.some((mic) => mic.id === value);
  return (
    <select
      value={value}
      onFocus={refresh}
      onChange={(event) => onChange(event.target.value)}
    >
      <option value="">Mac default (System Settings → Sound)</option>
      {microphones.map((mic) => (
        <option key={mic.id} value={mic.id}>
          {mic.name}
        </option>
      ))}
      {missing && (
        <option value={value}>Not connected (uses the default)</option>
      )}
    </select>
  );
}

/** The settings themselves (the Settings tab). */
function SettingsPage({
  snapshot,
  error,
  save,
  run,
  patch,
}: {
  snapshot: Snapshot;
  error: string | null;
  save: (changes: Partial<SettingsData>) => Promise<boolean>;
  run: (action: Promise<unknown>) => void;
  patch: (changes: Partial<Snapshot>) => void;
}) {
  const { settings, permissions, history } = snapshot;
  const isMac = snapshot.platform === "macos";
  return (
    <>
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
        <PermissionRows
          permissions={permissions}
          run={run}
          microphone="To hear you while the shortcut is held, or a meeting is recorded."
          accessibility="To paste into other apps. Without it, text is copied instead."
        />
      </Section>

      <Section title="Dictation">
        <Row
          label="Shortcut"
          description={shortcutDescription(settings.shortcut)}
        >
          <ShortcutField
            value={settings.shortcut}
            onChange={(shortcut) => save({ shortcut })}
            allowFn={isMac}
          />
        </Row>
        <Row
          label="Language"
          description={
            settings.shortcut === FN
              ? "Also switchable from the menu bar, or by pressing the key under Esc while holding Fn (also during a dictation)."
              : "Also switchable from the menu bar."
          }
        >
          <LanguageSelect
            value={settings.language}
            onChange={(language) => void save({ language })}
          />
        </Row>
        <Row
          label="Language shortcut"
          stacked
          description={
            settings.languageShortcut
              ? `Switches between ${languageName(settings.languagePair[0])} and ${languageName(settings.languagePair[1])}. The menu bar shows the current one.`
              : "Optional: a shortcut that switches between two languages."
          }
        >
          <LanguageSelect
            value={settings.languagePair[0]}
            onChange={(first) =>
              void save({ languagePair: [first, settings.languagePair[1]] })
            }
          />
          <LanguageSelect
            value={settings.languagePair[1]}
            onChange={(second) =>
              void save({ languagePair: [settings.languagePair[0], second] })
            }
          />
          <ShortcutField
            value={settings.languageShortcut}
            onChange={(languageShortcut) => save({ languageShortcut })}
          />
          {settings.languageShortcut && (
            <button
              type="button"
              className="link"
              onClick={() => void save({ languageShortcut: "" })}
            >
              Remove
            </button>
          )}
        </Row>
        <Row
          label="Microphone"
          description="With headphones, picking the Mac's microphone keeps your music sounding normal: Bluetooth headphones switch to a call mode while their microphone records."
        >
          <MicrophoneSelect
            value={settings.microphone}
            onChange={(microphone) => void save({ microphone })}
          />
        </Row>
        <Row
          label="Keep meeting recordings"
          description="Keep a meeting's recording after it is transcribed, so you can still save it as a sound file (about 115 MB an hour, deleted with the meeting). Off: deleted once transcribed."
        >
          <Toggle
            checked={settings.keepMeetingAudio}
            onChange={(keepMeetingAudio) => void save({ keepMeetingAudio })}
          />
        </Row>
        <Row
          label="Mute other sounds"
          description="Mutes music and videos while you dictate, and turns the sound back on when you let go. Not during meeting notes."
        >
          <Toggle
            checked={settings.muteWhileDictating}
            onChange={(muteWhileDictating) => void save({ muteWhileDictating })}
          />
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
    </>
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

function languageName(code: Language): string {
  return LANGUAGES.find((language) => language.code === code)?.name ?? code;
}

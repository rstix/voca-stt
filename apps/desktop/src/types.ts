// Mirrors the Rust types sent over IPC (see src-tauri/src). Keep the two in sync.

export type Language = "en" | "cs" | "es";

export const LANGUAGES: { code: Language; name: string }[] = [
  { code: "en", name: "English" },
  { code: "cs", name: "Čeština" },
  { code: "es", name: "Español" },
];

export interface Settings {
  /** Accelerator such as "Control+Alt+Space". */
  shortcut: string;
  language: Language;
  autoPaste: boolean;
  restoreClipboard: boolean;
  keepHistory: boolean;
  /** The Voca server, e.g. "http://127.0.0.1:8787". */
  serverUrl: string;
  /** The first-run setup guide was finished or skipped. */
  setupComplete: boolean;
  /** The two languages the language shortcut switches between. */
  languagePair: [Language, Language];
  /** Accelerator that switches between `languagePair`; empty for none. */
  languageShortcut: string;
}

/** Who an access token belongs to, from the server's /v1/me. */
export interface Account {
  user: string;
  minutesUsedToday: number;
  dailyLimitMinutes: number;
}

export type Outcome =
  "pasted" | "copied" | "copiedNeedsAccessibility" | "nothingHeard";

export type Status =
  | { phase: "idle" }
  | { phase: "recording"; language: Language }
  | { phase: "finalizing"; language: Language }
  | { phase: "inserting" }
  | { phase: "finished"; outcome: Outcome }
  | { phase: "error"; message: string };

export type PermissionState =
  "granted" | "denied" | "restricted" | "notDetermined" | "unsupported";

export interface Permissions {
  microphone: PermissionState;
  accessibility: PermissionState;
}

export interface HistoryEntry {
  id: number;
  text: string;
  language: Language;
  createdAtMs: number;
}

export interface Snapshot {
  settings: Settings;
  status: Status;
  permissions: Permissions;
  history: HistoryEntry[];
  hasAccessToken: boolean;
  shortcutError: string | null;
  platform: string;
  version: string;
}

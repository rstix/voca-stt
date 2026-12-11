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
  /** Mute the Mac's sound while a dictation is recorded. */
  muteWhileDictating: boolean;
  /** The microphone's device id; empty for the Mac's default input. */
  microphone: string;
  /** Keep meeting recordings after they are transcribed. */
  keepMeetingAudio: boolean;
}

/** A microphone that can be chosen in Settings. */
export interface Microphone {
  id: string;
  name: string;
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

export type MeetingStatus =
  | { state: "recording" }
  /** Recorded, waiting to be transcribed (that's when it costs) or deleted. */
  | { state: "recorded" }
  | { state: "transcribing" }
  | { state: "done" }
  /** The recording is kept, so it can be transcribed again. */
  | { state: "failed"; message: string }
  /** Voca quit while recording; what was recorded until then is kept. */
  | { state: "interrupted" };

export interface Meeting {
  id: number;
  startedAtMs: number;
  language: Language;
  /** Known once recording stops. */
  durationSeconds: number;
  status: MeetingStatus;
  /** Names given to speakers, by speaker key. */
  speakerNames: Record<string, string>;
  /** Something to know about the recording, e.g. that the Mac's audio was missing. */
  note: string | null;
  /** What transcribing it cost in US dollars (the server's estimate), once transcribed. */
  costUsd: number | null;
  /** Whether its recording is still on this Mac (so it can be saved as a sound file). */
  hasRecording: boolean;
}

/** The meeting being recorded. */
export interface LiveMeeting {
  id: number;
  /** Recorded so far (pauses left out), when the list was sent. */
  seconds: number;
  paused: boolean;
}

/** The Meetings page's list, newest first. */
export interface MeetingList {
  meetings: Meeting[];
  recording: LiveMeeting | null;
  /** Why the last meeting couldn't start (or pause, or resume). */
  error: string | null;
}

export interface Speaker {
  key: string;
  name: string;
}

export interface Paragraph {
  /** When it starts, e.g. "4:05". */
  time: string;
  /** The speaker's key. */
  speaker: string;
  text: string;
}

export interface MeetingDetail {
  meeting: Meeting;
  speakers: Speaker[];
  paragraphs: Paragraph[];
}

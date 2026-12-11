// Typed wrappers around the Rust commands (src-tauri/src/commands.rs) and events.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";

import type {
  Account,
  HistoryEntry,
  MeetingDetail,
  MeetingList,
  Microphone,
  Permissions,
  Settings,
  Snapshot,
  Status,
} from "./types";

export const api = {
  getSnapshot: () => invoke<Snapshot>("get_snapshot"),
  /** Sends only the changed fields; Rust applies changes one at a time. */
  updateSettings: (changes: Partial<Settings>) =>
    invoke<Settings>("update_settings", { changes }),
  setShortcutSuspended: (suspended: boolean) =>
    invoke<void>("set_shortcut_suspended", { suspended }),
  getPermissions: () => invoke<Permissions>("get_permissions"),
  requestMicrophoneAccess: () => invoke<void>("request_microphone_access"),
  requestAccessibilityAccess: () =>
    invoke<boolean>("request_accessibility_access"),
  openPrivacySettings: (pane: "microphone" | "accessibility") =>
    invoke<void>("open_privacy_settings", { pane }),
  copyHistoryEntry: (id: number) => invoke<void>("copy_history_entry", { id }),
  clearHistory: () => invoke<void>("clear_history"),
  openLogsFolder: () => invoke<void>("open_logs_folder"),
  /** Saves the access token (empty removes it); returns whether one is set. */
  setAccessToken: (token: string) =>
    invoke<boolean>("set_access_token", { token }),
  testConnection: () => invoke<Account>("test_connection"),
  listMeetings: () => invoke<MeetingList>("list_meetings"),
  /** Resolves once the microphone is on. */
  startMeeting: () => invoke<void>("start_meeting"),
  listMicrophones: () => invoke<Microphone[]>("list_microphones"),
  overlayRendered: () => invoke<void>("overlay_rendered"),
  pauseMeeting: () => invoke<void>("pause_meeting"),
  resumeMeeting: () => invoke<void>("resume_meeting"),
  stopMeeting: () => invoke<void>("stop_meeting"),
  getMeeting: (id: number) => invoke<MeetingDetail>("get_meeting", { id }),
  transcribeMeeting: (id: number) => invoke<void>("transcribe_meeting", { id }),
  deleteMeeting: (id: number) => invoke<void>("delete_meeting", { id }),
  /** An empty name goes back to "Speaker N". */
  renameSpeaker: (id: number, speaker: string, name: string) =>
    invoke<MeetingDetail>("rename_speaker", { id, speaker, name }),
  copyMeeting: (id: number) => invoke<void>("copy_meeting", { id }),
  saveMeetingRecording: (id: number) =>
    invoke<string>("save_meeting_recording", { id }),
};

/** Event names and payloads emitted by the Rust side (app_state.rs). */
interface EventPayloads {
  "voca://state": Status;
  "voca://settings": Settings;
  "voca://history": HistoryEntry[];
  "voca://permissions": Permissions;
  /** Microphone level, RMS 0..1. */
  "voca://level": number;
  "voca://meetings": MeetingList;
  /** Which page the settings window should show (from the menu bar). */
  "voca://navigate": Page;
}

export type Page = "settings" | "meetings";

/** Subscribes to a Rust event for the lifetime of the component. */
export function useVocaEvent<K extends keyof EventPayloads>(
  name: K,
  handler: (payload: EventPayloads[K]) => void,
) {
  const latest = useRef(handler);
  useEffect(() => {
    latest.current = handler;
  });
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<EventPayloads[K]>(name, (event) =>
      latest.current(event.payload),
    ).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [name]);
}

/** Turns an IPC rejection (a Rust `Err(String)`) into a message. */
export function errorMessage(error: unknown): string {
  return typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : "Something went wrong.";
}

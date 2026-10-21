// Progress of the first-run setup guide, worked out from what the Rust side reports.

import type { PermissionState, Permissions, Status } from "./types";

const allowed = (state: PermissionState) =>
  state === "granted" || state === "unsupported";

export function permissionsDone(permissions: Permissions): boolean {
  return allowed(permissions.microphone) && allowed(permissions.accessibility);
}

/** How the practice dictation in the "Try it" step is going. */
export interface Attempt {
  tone: "working" | "ok" | "problem";
  text: string;
}

/**
 * Describes a status for the "Try it" step. Returns null when idle, so the step keeps showing
 * how the last attempt ended.
 */
export function describeAttempt(status: Status): Attempt | null {
  switch (status.phase) {
    case "idle":
      return null;
    case "recording":
      return {
        tone: "working",
        text: "Listening… release the keys when you're done.",
      };
    case "finalizing":
      return { tone: "working", text: "Transcribing…" };
    case "inserting":
      return { tone: "working", text: "Pasting…" };
    case "error":
      return { tone: "problem", text: status.message };
    case "finished":
      switch (status.outcome) {
        case "pasted":
          return {
            tone: "ok",
            text: "It works. Voca pastes wherever your cursor is, in any app.",
          };
        case "copiedNeedsAccessibility":
          return {
            tone: "problem",
            text: "Voca heard you but can't paste yet. Allow Accessibility in step 1, then try again.",
          };
        case "copied":
          return {
            tone: "problem",
            text: "Voca copied the text instead of pasting it, because “Paste automatically” is off in Settings.",
          };
        case "nothingHeard":
          return {
            tone: "problem",
            text: "Didn't catch anything. Hold the keys while you say a full sentence.",
          };
      }
  }
}

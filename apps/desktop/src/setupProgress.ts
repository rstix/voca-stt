// Progress of the first-run setup guide, worked out from what the Rust side reports.

import type { PermissionState, Permissions, Status } from "./types";

/** Allowed, or not needed on this platform. */
export const isAllowed = (state: PermissionState) =>
  state === "granted" || state === "unsupported";

export function permissionsDone(permissions: Permissions): boolean {
  return (
    isAllowed(permissions.microphone) && isAllowed(permissions.accessibility)
  );
}

/** How the practice dictation in the "Try it" step is going. */
export interface Attempt {
  tone: "working" | "ok" | "problem";
  text: string;
}

/**
 * What the "Try it" step shows after a status change. Once idle it keeps showing how the last
 * attempt ended, but drops one that was still in progress (a tap too short to record, or a
 * cancelled recording, goes straight back to idle).
 */
export function nextAttempt(
  previous: Attempt | null,
  status: Status,
): Attempt | null {
  const next = describeAttempt(status);
  if (next) return next;
  return previous?.tone === "working" ? null : previous;
}

/** Describes a status for the "Try it" step, or null when idle. */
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
          // Only happens with "Paste automatically" off: working as set up.
          return {
            tone: "ok",
            text: "It works. Voca copied the text for you to paste with ⌘V, because “Paste automatically” is off.",
          };
        case "nothingHeard":
          return {
            tone: "problem",
            text: "Didn't catch anything. Hold the keys while you say a full sentence.",
          };
      }
  }
}

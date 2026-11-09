// How meetings are shown: lengths, dates and statuses.

import type { Meeting } from "./types";

/** "0:42", "12:34", "1:02:03": a running clock. */
export function clock(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor(total / 60) % 60;
  const rest = String(total % 60).padStart(2, "0");
  return hours > 0
    ? `${hours}:${String(minutes).padStart(2, "0")}:${rest}`
    : `${minutes}:${rest}`;
}

/** "Under a minute", "45 min", "1 h 5 min". */
export function meetingLength(seconds: number): string {
  const minutes = Math.round(seconds / 60);
  if (minutes < 1) return "Under a minute";
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest === 0 ? `${hours} h` : `${hours} h ${rest} min`;
}

/** What a transcript cost: "≈ $0.04", or "< $0.01" for a short one. */
export function meetingCost(usd: number): string {
  return usd < 0.005 ? "< $0.01" : `≈ $${usd.toFixed(2)}`;
}

/** "Tue 21 Oct, 14:05" in the user's locale. */
export function meetingDate(ms: number): string {
  return new Date(ms).toLocaleString([], {
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** A short status for the list; empty when the transcript is ready. */
export function statusLabel(meeting: Meeting): string {
  switch (meeting.status.state) {
    case "recording":
      return "Recording…";
    case "recorded":
      return "Not transcribed yet";
    case "transcribing":
      return "Transcribing…";
    case "done":
      return "";
    case "failed":
      return "Not transcribed";
    case "interrupted":
      return "Interrupted: Voca quit while recording";
  }
}

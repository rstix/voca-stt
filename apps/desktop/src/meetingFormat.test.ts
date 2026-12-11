import { describe, expect, it } from "vitest";

import type { Meeting, MeetingStatus } from "./types";

import {
  clock,
  meetingCost,
  meetingLength,
  statusLabel,
} from "./meetingFormat";

describe("clock", () => {
  it("shows hours only when needed", () => {
    expect(clock(0)).toBe("0:00");
    expect(clock(42.9)).toBe("0:42");
    expect(clock(754)).toBe("12:34");
    expect(clock(3723)).toBe("1:02:03");
  });
});

describe("meetingLength", () => {
  it("rounds to minutes", () => {
    expect(meetingLength(20)).toBe("Under a minute");
    expect(meetingLength(45 * 60 + 10)).toBe("45 min");
    expect(meetingLength(60 * 60)).toBe("1 h");
    expect(meetingLength(65 * 60)).toBe("1 h 5 min");
  });
});

describe("meetingCost", () => {
  it("rounds to cents, and says when it's less than one", () => {
    expect(meetingCost(0.0817)).toBe("≈ $0.08");
    expect(meetingCost(1.2)).toBe("≈ $1.20");
    expect(meetingCost(0.0021)).toBe("< $0.01");
  });
});

describe("statusLabel", () => {
  const meeting = (status: MeetingStatus): Meeting => ({
    id: 1,
    startedAtMs: 1,
    language: "en",
    durationSeconds: 60,
    status,
    speakerNames: {},
    note: null,
    costUsd: null,
    hasRecording: false,
  });

  it("says when a recording waits to be transcribed", () => {
    expect(statusLabel(meeting({ state: "recorded" }))).toBe(
      "Not transcribed yet",
    );
  });

  it("says nothing once the transcript is ready", () => {
    expect(statusLabel(meeting({ state: "done" }))).toBe("");
    expect(statusLabel(meeting({ state: "failed", message: "Offline" }))).toBe(
      "Not transcribed",
    );
  });
});

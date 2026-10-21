import { describe, expect, it } from "vitest";

import type { Outcome } from "./types";

import { describeAttempt, nextAttempt, permissionsDone } from "./setupProgress";

describe("permissionsDone", () => {
  it("needs both the microphone and Accessibility", () => {
    expect(
      permissionsDone({ microphone: "granted", accessibility: "granted" }),
    ).toBe(true);
    expect(
      permissionsDone({ microphone: "granted", accessibility: "denied" }),
    ).toBe(false);
    expect(
      permissionsDone({
        microphone: "notDetermined",
        accessibility: "granted",
      }),
    ).toBe(false);
  });

  it("counts permissions this platform doesn't have as done", () => {
    expect(
      permissionsDone({
        microphone: "unsupported",
        accessibility: "unsupported",
      }),
    ).toBe(true);
  });
});

describe("nextAttempt", () => {
  const idle = { phase: "idle" } as const;

  it("keeps how the last attempt ended while idle", () => {
    const pasted = describeAttempt({ phase: "finished", outcome: "pasted" });
    expect(nextAttempt(pasted, idle)).toBe(pasted);
    const failed = describeAttempt({ phase: "error", message: "Oops." });
    expect(nextAttempt(failed, idle)).toBe(failed);
  });

  it("drops an attempt that went straight back to idle", () => {
    // A tap shorter than the minimum recording, or a cancelled one.
    const listening = nextAttempt(null, { phase: "recording", language: "en" });
    expect(listening?.tone).toBe("working");
    expect(nextAttempt(listening, idle)).toBeNull();
  });
});

describe("describeAttempt", () => {
  it("follows a dictation from recording to pasted", () => {
    const tones = [
      describeAttempt({ phase: "recording", language: "cs" }),
      describeAttempt({ phase: "finalizing", language: "cs" }),
      describeAttempt({ phase: "inserting" }),
      describeAttempt({ phase: "finished", outcome: "pasted" }),
    ].map((attempt) => attempt?.tone);
    expect(tones).toEqual(["working", "working", "working", "ok"]);
  });

  it("points to Accessibility when Voca could only copy", () => {
    const attempt = describeAttempt({
      phase: "finished",
      outcome: "copiedNeedsAccessibility",
    });
    expect(attempt?.tone).toBe("problem");
    expect(attempt?.text).toContain("Accessibility");
  });

  it("passes errors on as they are", () => {
    const message = "Can't reach the Voca server at http://127.0.0.1:8787.";
    expect(describeAttempt({ phase: "error", message })).toEqual({
      tone: "problem",
      text: message,
    });
  });

  it("counts pasting, or copying with auto-paste off, as success", () => {
    const tone = (outcome: Outcome) =>
      describeAttempt({ phase: "finished", outcome })?.tone;
    expect(tone("pasted")).toBe("ok");
    expect(tone("copied")).toBe("ok");
    expect(tone("copiedNeedsAccessibility")).toBe("problem");
    expect(tone("nothingHeard")).toBe("problem");
  });
});

import { describe, expect, it } from "vitest";

import { describeAttempt, permissionsDone } from "./setupProgress";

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

describe("describeAttempt", () => {
  it("keeps the last result while idle", () => {
    expect(describeAttempt({ phase: "idle" })).toBeNull();
  });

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

  it("only counts a paste as success", () => {
    for (const outcome of ["copied", "nothingHeard"] as const) {
      expect(describeAttempt({ phase: "finished", outcome })?.tone).toBe(
        "problem",
      );
    }
  });
});

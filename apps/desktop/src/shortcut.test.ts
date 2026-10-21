import { describe, expect, it } from "vitest";

import {
  FN,
  acceleratorFromEvent,
  formatAccelerator,
  isTypingSafe,
} from "./shortcut";

const press = (code: string, modifiers: Partial<KeyboardEvent> = {}) => ({
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...modifiers,
});

describe("acceleratorFromEvent", () => {
  it("builds accelerators in the order the Rust side expects", () => {
    expect(
      acceleratorFromEvent(press("Space", { ctrlKey: true, altKey: true })),
    ).toBe("Control+Alt+Space");
    expect(
      acceleratorFromEvent(press("KeyD", { metaKey: true, shiftKey: true })),
    ).toBe("Shift+Super+KeyD");
  });

  it("waits while only modifiers are held", () => {
    expect(acceleratorFromEvent(press("AltLeft", { altKey: true }))).toBeNull();
    expect(acceleratorFromEvent(press("MetaRight"))).toBeNull();
  });

  it("ignores keys the shortcut API can't register", () => {
    expect(acceleratorFromEvent(press("IntlBackslash"))).toBeNull();
    expect(acceleratorFromEvent(press("F25"))).toBeNull();
  });
});

describe("isTypingSafe", () => {
  it("requires Control, Option or Command unless it's an F-key", () => {
    expect(isTypingSafe("Control+Alt+Space")).toBe(true);
    expect(isTypingSafe("F13")).toBe(true);
    expect(isTypingSafe("Shift+KeyA")).toBe(false);
    expect(isTypingSafe("Space")).toBe(false);
  });

  it("allows holding Fn on its own", () => {
    expect(isTypingSafe(FN)).toBe(true);
  });
});

describe("formatAccelerator", () => {
  it("uses macOS symbols in the standard order", () => {
    expect(formatAccelerator("Control+Alt+Space")).toBe("⌃⌥Space");
    expect(formatAccelerator("Shift+Super+KeyD")).toBe("⇧⌘D");
    expect(formatAccelerator("Control+Digit1")).toBe("⌃1");
    expect(formatAccelerator("Alt+Backquote")).toBe("⌥`");
    expect(formatAccelerator(FN)).toBe("Fn (🌐)");
  });
});

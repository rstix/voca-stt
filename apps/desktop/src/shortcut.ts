// Shortcut recording and display. Accelerators use the names the Rust side parses
// (global-hotkey): modifiers Control/Alt/Shift/Super, keys as W3C `code` values.

const MODIFIER_CODES = new Set([
  "ShiftLeft",
  "ShiftRight",
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "MetaLeft",
  "MetaRight",
  "CapsLock",
  "Fn",
]);

const PUNCTUATION_CODES = [
  "Backquote",
  "Backslash",
  "BracketLeft",
  "BracketRight",
  "Comma",
  "Equal",
  "Minus",
  "Period",
  "Quote",
  "Semicolon",
  "Slash",
];

const NAMED_CODES = [
  "Space",
  "Enter",
  "Tab",
  "Backspace",
  "Delete",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
];

const KEY_SYMBOLS: Record<string, string> = {
  Enter: "↩",
  Tab: "⇥",
  Backspace: "⌫",
  Delete: "⌦",
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  Backquote: "`",
  Backslash: "\\",
  BracketLeft: "[",
  BracketRight: "]",
  Comma: ",",
  Equal: "=",
  Minus: "-",
  Period: ".",
  Quote: "'",
  Semicolon: ";",
  Slash: "/",
};

const MODIFIERS: [name: string, symbol: string][] = [
  ["Control", "⌃"],
  ["Alt", "⌥"],
  ["Shift", "⇧"],
  ["Super", "⌘"],
];

type KeyPress = Pick<
  KeyboardEvent,
  "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey"
>;

function isSupportedKey(code: string): boolean {
  return (
    /^Key[A-Z]$/.test(code) ||
    /^Digit[0-9]$/.test(code) ||
    /^F([1-9]|1[0-9]|2[0-4])$/.test(code) ||
    PUNCTUATION_CODES.includes(code) ||
    NAMED_CODES.includes(code)
  );
}

/**
 * Builds an accelerator from a keydown, e.g. "Control+Alt+Space".
 * Returns null while only modifier keys are held or for unsupported keys.
 */
export function acceleratorFromEvent(event: KeyPress): string | null {
  if (MODIFIER_CODES.has(event.code) || !isSupportedKey(event.code)) {
    return null;
  }
  const parts: string[] = [];
  if (event.ctrlKey) parts.push("Control");
  if (event.altKey) parts.push("Alt");
  if (event.shiftKey) parts.push("Shift");
  if (event.metaKey) parts.push("Super");
  parts.push(event.code);
  return parts.join("+");
}

/** The setting for holding the Fn (🌐) key on its own (macOS). Same as `shortcut::FN` in Rust. */
export const FN = "Fn";

/** Same rule as the Rust side: needs ⌃, ⌥ or ⌘ unless it is an F-key. */
export function isTypingSafe(accelerator: string): boolean {
  if (accelerator === FN) return true;
  const parts = accelerator.split("+");
  const key = parts[parts.length - 1] ?? "";
  return (
    /^F\d+$/.test(key) ||
    parts.some((part) => ["Control", "Alt", "Super"].includes(part))
  );
}

/** Displays an accelerator with macOS symbols, e.g. "⌃⌥Space". */
export function formatAccelerator(accelerator: string): string {
  if (accelerator === FN) return "Fn (🌐)";
  const parts = accelerator.split("+");
  const key = parts[parts.length - 1] ?? "";
  const modifiers = MODIFIERS.filter(([name]) => parts.includes(name))
    .map(([, symbol]) => symbol)
    .join("");
  const keyLabel =
    KEY_SYMBOLS[key] ?? key.replace(/^Key/, "").replace(/^Digit/, "");
  return modifiers + keyLabel;
}

/** What the shortcut row says, including the macOS setting Fn needs. */
export function shortcutDescription(accelerator: string): string {
  return accelerator === FN
    ? "Hold Fn to record. In System Settings → Keyboard, set “Press 🌐 key to” to “Do Nothing”, or macOS reacts to it too."
    : "Hold to record, release to insert.";
}

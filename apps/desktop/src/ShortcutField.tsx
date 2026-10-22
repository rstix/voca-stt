// Click, then press a key combination; or (on macOS) choose holding Fn. The global shortcut is
// paused while recording, otherwise pressing the current shortcut would start a dictation.

import { useEffect, useRef, useState } from "react";

import { api, errorMessage } from "./api";
import {
  FN,
  acceleratorFromEvent,
  formatAccelerator,
  isTypingSafe,
} from "./shortcut";

interface Props {
  value: string;
  onChange: (accelerator: string) => Promise<unknown>;
  /** Offer holding Fn (macOS only). */
  allowFn?: boolean;
  /** Shown when no shortcut is set (an empty value). */
  placeholder?: string;
}

export function ShortcutField({
  value,
  onChange,
  allowFn = false,
  placeholder = "Set shortcut",
}: Props) {
  const [recording, setRecording] = useState(false);
  const [hint, setHint] = useState<string | null>(null);
  const field = useRef<HTMLDivElement>(null);

  const start = () => {
    setRecording(true);
    setHint("Press the new shortcut, or Esc to cancel");
    void api.setShortcutSuspended(true);
  };

  const resume = () =>
    api
      .setShortcutSuspended(false)
      .catch((reason: unknown) => setHint(errorMessage(reason)));

  const stop = () => {
    setRecording(false);
    setHint(null);
    void resume();
  };

  const onKeyDown = async (event: KeyboardEvent) => {
    event.preventDefault();
    event.stopPropagation();
    const modified =
      event.ctrlKey || event.altKey || event.metaKey || event.shiftKey;
    if (event.code === "Escape" && !modified) {
      stop();
      return;
    }
    const accelerator = acceleratorFromEvent(event);
    if (!accelerator) return; // still holding modifiers only
    if (!isTypingSafe(accelerator)) {
      setHint("Include ⌃, ⌥ or ⌘ so it doesn't interfere with typing");
      return;
    }
    setRecording(false);
    setHint(null);
    // Saving registers the new shortcut. Resume afterwards in every case: on failure the old
    // one comes back, and re-picking the current shortcut doesn't re-register anything.
    await onChange(accelerator);
    void resume();
  };

  // While recording, listen to the whole window, not the button: WebKit on macOS doesn't focus
  // a button when it's clicked, so the button itself would never see the key presses. The
  // listeners call the latest handlers, which see the current props and state.
  const latest = useRef({ onKeyDown, stop });
  useEffect(() => {
    latest.current = { onKeyDown, stop };
  });
  useEffect(() => {
    if (!recording) return;
    const keyDown = (event: KeyboardEvent) =>
      void latest.current.onKeyDown(event);
    // Clicking elsewhere, or switching to another app, cancels (and brings the old shortcut back).
    const mouseDown = (event: MouseEvent) => {
      if (!field.current?.contains(event.target as Node)) latest.current.stop();
    };
    const blur = () => latest.current.stop();
    window.addEventListener("keydown", keyDown, true);
    window.addEventListener("mousedown", mouseDown, true);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keydown", keyDown, true);
      window.removeEventListener("mousedown", mouseDown, true);
      window.removeEventListener("blur", blur);
    };
  }, [recording]);

  return (
    <div className="shortcut-field" ref={field}>
      <button
        type="button"
        className={`shortcut-button${recording ? " is-recording" : ""}`}
        onClick={recording ? stop : start}
      >
        {recording
          ? "Press shortcut…"
          : value
            ? formatAccelerator(value)
            : placeholder}
      </button>
      {allowFn && value !== FN && !recording && (
        // The page never sees Fn pressed on its own, so it's chosen with a button.
        <button
          type="button"
          className="link"
          onClick={() => void onChange(FN)}
        >
          Use Fn
        </button>
      )}
      {hint && <span className="hint">{hint}</span>}
    </div>
  );
}

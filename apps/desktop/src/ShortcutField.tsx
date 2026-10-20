// Click, then press a key combination. The global shortcut is paused while recording,
// otherwise pressing the current shortcut would start a dictation instead.

import { useState, type KeyboardEvent } from "react";

import { api, errorMessage } from "./api";
import {
  acceleratorFromEvent,
  formatAccelerator,
  isTypingSafe,
} from "./shortcut";

interface Props {
  value: string;
  onChange: (accelerator: string) => Promise<unknown>;
}

export function ShortcutField({ value, onChange }: Props) {
  const [recording, setRecording] = useState(false);
  const [hint, setHint] = useState<string | null>(null);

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

  const onKeyDown = async (event: KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return;
    event.preventDefault();
    const modified =
      event.ctrlKey || event.altKey || event.metaKey || event.shiftKey;
    if (event.code === "Escape" && !modified) {
      stop();
      return;
    }
    const accelerator = acceleratorFromEvent(event.nativeEvent);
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

  return (
    <div className="shortcut-field">
      <button
        type="button"
        className={`shortcut-button${recording ? " is-recording" : ""}`}
        onClick={recording ? stop : start}
        onKeyDown={onKeyDown}
        onBlur={() => recording && stop()}
      >
        {recording ? "Press shortcut…" : formatAccelerator(value)}
      </button>
      {hint && <span className="hint">{hint}</span>}
    </div>
  );
}

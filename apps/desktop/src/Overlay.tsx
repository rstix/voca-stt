// The recording indicator: a small pill near the bottom of the screen. Rust shows and hides
// the window; this component only renders the current state.

import { useCallback, useEffect, useState } from "react";

import { api, useVocaEvent } from "./api";
import type { Outcome, Status } from "./types";
import "./overlay.css";

const BAR_SHAPE = [0.55, 0.8, 1, 0.8, 0.55];

const OUTCOME_TEXT: Record<Outcome, string> = {
  pasted: "Pasted",
  copied: "Copied · press ⌘V to paste",
  copiedNeedsAccessibility: "Copied · allow Accessibility to auto-paste",
  nothingHeard: "Didn't catch anything",
};

/** RMS level to 0..1 on a dB scale: −55 dBFS (room noise) → 0, −10 dBFS (loud) → 1. */
function loudness(rms: number): number {
  if (rms <= 0) return 0;
  const db = 20 * Math.log10(rms);
  return Math.min(1, Math.max(0, (db + 55) / 45));
}

function formatElapsed(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

export function Overlay() {
  const [view, setView] = useState<{
    status: Status;
    recordingSince: number | null;
  }>({ status: { phase: "idle" }, recordingSince: null });
  const [level, setLevel] = useState(0);
  const [now, setNow] = useState(0);

  const showStatus = useCallback((status: Status) => {
    const timestamp = Date.now();
    setView((previous) => ({
      status,
      recordingSince:
        status.phase === "recording"
          ? (previous.recordingSince ?? timestamp)
          : null,
    }));
    if (status.phase === "recording") setNow(timestamp);
    else setLevel(0);
    // Tells Voca the page is alive: if it doesn't hear this after showing the window, it
    // reloads the page (see windows.rs).
    if (status.phase !== "idle") api.overlayRendered().catch(() => undefined);
  }, []);

  useVocaEvent("voca://state", showStatus);
  useVocaEvent("voca://level", setLevel);

  useEffect(() => {
    api
      .getSnapshot()
      .then((snapshot) => showStatus(snapshot.status))
      .catch(() => undefined);
  }, [showStatus]);

  const recording = view.status.phase === "recording";
  useEffect(() => {
    if (!recording) return;
    const timer = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(timer);
  }, [recording]);

  const { status } = view;
  if (status.phase === "idle") return <div className="overlay" />;

  return (
    <div className="overlay">
      <div className={`pill pill-${status.phase}`} role="status">
        {status.phase === "recording" && (
          <>
            <span className="rec-dot" aria-hidden />
            <span className="bars" aria-hidden>
              {BAR_SHAPE.map((shape, index) => (
                <span
                  key={index}
                  className="bar"
                  style={{
                    height: `${Math.round(18 + 82 * shape * loudness(level))}%`,
                  }}
                />
              ))}
            </span>
            <span className="elapsed">
              {formatElapsed(
                view.recordingSince ? now - view.recordingSince : 0,
              )}
            </span>
            <span className="language">{status.language.toUpperCase()}</span>
          </>
        )}
        {(status.phase === "finalizing" || status.phase === "inserting") && (
          <>
            <span className="spinner" aria-hidden />
            <span className="label">
              {status.phase === "finalizing" ? "Transcribing…" : "Pasting…"}
            </span>
          </>
        )}
        {status.phase === "finished" && (
          <>
            <span
              className={`badge ${status.outcome === "pasted" ? "badge-ok" : "badge-info"}`}
              aria-hidden
            >
              {status.outcome === "pasted" ? "✓" : "i"}
            </span>
            <span className="label">{OUTCOME_TEXT[status.outcome]}</span>
          </>
        )}
        {status.phase === "error" && (
          <>
            <span className="badge badge-error" aria-hidden>
              !
            </span>
            <span className="label label-error">{status.message}</span>
          </>
        )}
      </div>
    </div>
  );
}

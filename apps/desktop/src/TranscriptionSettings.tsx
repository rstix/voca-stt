// Where recordings go: the Voca server address and the person's access token. The token is
// write-only here: Rust stores it and only ever reports whether one is set.

import { useEffect, useRef, useState, type FormEvent } from "react";

import { api, errorMessage } from "./api";
import type { Account } from "./types";

interface Props {
  serverUrl: string;
  hasAccessToken: boolean;
  onSaveServerUrl: (serverUrl: string) => Promise<boolean>;
  onAccessTokenChange: (hasAccessToken: boolean) => void;
  /** Told whether the last connection check succeeded (the setup guide uses it). */
  onConnectionChange?: (connected: boolean) => void;
  /**
   * Check a saved token when shown, and again whenever the window comes back to the front
   * until a check succeeds (say, after starting the server).
   */
  checkOnOpen?: boolean;
}

/** An address being edited, and the saved address it started from. */
interface Draft {
  text: string;
  base: string;
}

type Check =
  | { state: "idle" }
  | { state: "checking" }
  | { state: "ok"; account: Account }
  | { state: "failed"; message: string };

export function TranscriptionSettings({
  serverUrl,
  hasAccessToken,
  onSaveServerUrl,
  onAccessTokenChange,
  onConnectionChange,
  checkOnOpen = false,
}: Props) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const saving = useRef<Promise<boolean> | null>(null);
  const [token, setToken] = useState("");
  const [tokenError, setTokenError] = useState<string | null>(null);
  const [check, setCheckState] = useState<Check>({ state: "idle" });
  // Numbers each connection check. Only the newest one's result is shown, so a slow answer
  // about an old address or token can't overwrite a newer one.
  const latestCheck = useRef(0);
  const setCheck = (next: Check) => {
    setCheckState(next);
    onConnectionChange?.(next.state === "ok");
  };
  // Forgets the last result (the address or token changed), including a check still running.
  const resetCheck = () => {
    latestCheck.current += 1;
    setCheck({ state: "idle" });
  };

  // An edit is dropped once the saved address changes (it was saved, or changed elsewhere).
  const editing = draft !== null && draft.base === serverUrl ? draft : null;
  const url = editing?.text ?? serverUrl;

  // Saves an edited address. Resolves to false if it was refused (Settings shows why; the
  // edit stays so it can be fixed). Test connection waits for this, so it never checks an
  // old address.
  const saveUrl = (): Promise<boolean> => {
    if (saving.current) return saving.current;
    if (!editing) return Promise.resolve(true);
    // Same clean-up as Rust's normalize_server_url.
    const value = editing.text.trim().replace(/\/+$/, "");
    if (value === serverUrl) {
      setDraft(null);
      return Promise.resolve(true);
    }
    resetCheck();
    saving.current = onSaveServerUrl(value).finally(() => {
      saving.current = null;
    });
    return saving.current;
  };

  const saveToken = async (event: FormEvent) => {
    event.preventDefault();
    // An invite code (voca://…) also sets the server address, replacing any unsaved edit.
    const isInvite = token.trim().startsWith("voca://");
    try {
      onAccessTokenChange(await api.setAccessToken(token));
      setToken("");
      setTokenError(null);
      if (isInvite) setDraft(null);
    } catch (reason) {
      setTokenError(errorMessage(reason));
      return;
    }
    // Check the new token right away, so a typo shows up now rather than at the next dictation.
    void testConnection();
  };

  const removeToken = async () => {
    try {
      onAccessTokenChange(await api.setAccessToken(""));
      setTokenError(null);
      resetCheck();
    } catch (reason) {
      setTokenError(errorMessage(reason));
    }
  };

  const testConnection = async () => {
    // Save a pending address edit first (quick), then show progress for the check itself.
    if (!(await saveUrl())) return;
    const id = ++latestCheck.current;
    setCheck({ state: "checking" });
    let result: Check;
    try {
      result = { state: "ok", account: await api.testConnection() };
    } catch (reason) {
      result = { state: "failed", message: errorMessage(reason) };
    }
    if (id === latestCheck.current) setCheck(result);
  };

  // For checkOnOpen. The listener calls the latest version, which sees the current state.
  const recheck = useRef(() => {});
  useEffect(() => {
    recheck.current = () => {
      const settled = check.state === "idle" || check.state === "failed";
      if (hasAccessToken && settled) void testConnection();
    };
  });
  useEffect(() => {
    if (!checkOnOpen) return;
    recheck.current();
    const onFocus = () => recheck.current();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [checkOnOpen]);

  return (
    <>
      <div className="row">
        <div className="row-text">
          <span className="row-label">Server address</span>
          <span className="row-description">
            Your Voca server. The default is the one started with{" "}
            <code>uv run voca-api</code> on this Mac.
          </span>
        </div>
        <div className="row-control">
          <input
            className="text-input"
            type="url"
            value={url}
            spellCheck={false}
            onChange={(event) =>
              setDraft({ text: event.target.value, base: serverUrl })
            }
            onBlur={() => void saveUrl()}
            onKeyDown={(event) => {
              if (event.key === "Enter") void saveUrl();
            }}
          />
        </div>
      </div>
      <div className="row">
        <div className="row-text">
          <span className="row-label">Access token</span>
          <span className="row-description">
            {hasAccessToken
              ? "Saved on this Mac. Paste a new token or invite code to replace it."
              : "Paste the invite code or access token you were given."}
          </span>
          {tokenError && <span className="row-error">{tokenError}</span>}
        </div>
        <form
          className="row-control"
          onSubmit={(event) => void saveToken(event)}
        >
          <input
            className="text-input token-input"
            type="password"
            value={token}
            placeholder={hasAccessToken ? "••••••••" : "voca://… or voca_…"}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => setToken(event.target.value)}
          />
          <button type="submit" disabled={!token.trim()}>
            Save
          </button>
          {hasAccessToken && (
            <button type="button" onClick={() => void removeToken()}>
              Remove
            </button>
          )}
        </form>
      </div>
      <div className="row">
        <div className="row-text">
          <span className="row-label">Connection</span>
          <span
            className={`row-description${check.state === "failed" ? " row-error" : ""}`}
          >
            {check.state === "idle" && "Check the address and token."}
            {check.state === "checking" && "Checking…"}
            {check.state === "ok" &&
              `Connected to ${hostOf(serverUrl)} as ${check.account.user} · ${check.account.minutesUsedToday} of ${check.account.dailyLimitMinutes} minutes used today`}
            {check.state === "failed" && check.message}
          </span>
        </div>
        <div className="row-control">
          <button
            type="button"
            disabled={!hasAccessToken || check.state === "checking"}
            onClick={() => void testConnection()}
          >
            Test connection
          </button>
        </div>
      </div>
    </>
  );
}

/** "voca.example.com" for "https://voca.example.com", so it's clear which server answered. */
function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

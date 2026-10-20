// Where recordings go: the Voca server address and the person's access token. The token is
// write-only here: Rust stores it and only ever reports whether one is set.

import { useState, type FormEvent } from "react";

import { api, errorMessage } from "./api";
import type { Account } from "./types";

interface Props {
  serverUrl: string;
  hasAccessToken: boolean;
  onSaveServerUrl: (serverUrl: string) => Promise<boolean>;
  onAccessTokenChange: (hasAccessToken: boolean) => void;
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
}: Props) {
  const [url, setUrl] = useState(serverUrl);
  const [token, setToken] = useState("");
  const [tokenError, setTokenError] = useState<string | null>(null);
  const [check, setCheck] = useState<Check>({ state: "idle" });

  const saveUrl = async () => {
    if (url.trim() === serverUrl) return;
    setCheck({ state: "idle" });
    if (!(await onSaveServerUrl(url.trim()))) setUrl(serverUrl);
  };

  const saveToken = async (event: FormEvent) => {
    event.preventDefault();
    try {
      onAccessTokenChange(await api.setAccessToken(token));
      setToken("");
      setTokenError(null);
      setCheck({ state: "idle" });
    } catch (reason) {
      setTokenError(errorMessage(reason));
    }
  };

  const removeToken = async () => {
    onAccessTokenChange(await api.setAccessToken(""));
    setCheck({ state: "idle" });
  };

  const testConnection = async () => {
    setCheck({ state: "checking" });
    try {
      setCheck({ state: "ok", account: await api.testConnection() });
    } catch (reason) {
      setCheck({ state: "failed", message: errorMessage(reason) });
    }
  };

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
            onChange={(event) => setUrl(event.target.value)}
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
              ? "Saved on this Mac. Paste a new one to replace it."
              : "Ask whoever runs the server for one (voca-api token <name>)."}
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
            placeholder={hasAccessToken ? "••••••••" : "voca_…"}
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
              `Connected as ${check.account.user} · ${check.account.minutesUsedToday} of ${check.account.dailyLimitMinutes} minutes used today`}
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

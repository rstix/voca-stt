// Building blocks shared by the settings and the first-run setup screens.

import type { ReactNode } from "react";

import { api } from "./api";
import { isAllowed } from "./setupProgress";
import {
  LANGUAGES,
  type Language,
  type PermissionState,
  type Permissions,
} from "./types";

export function AppMark() {
  return (
    <svg className="app-mark" viewBox="0 0 40 40" aria-hidden>
      <rect width="40" height="40" rx="10" fill="url(#mark-gradient)" />
      <defs>
        <linearGradient id="mark-gradient" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#4f46e5" />
          <stop offset="1" stopColor="#9333ea" />
        </linearGradient>
      </defs>
      {[
        [11, 7],
        [15.5, 12],
        [20, 18],
        [24.5, 12],
        [29, 7],
      ].map(([x, h]) => (
        <rect
          key={x}
          x={(x ?? 0) - 1.5}
          y={20 - (h ?? 0) / 2}
          width="3"
          height={h}
          rx="1.5"
          fill="#fff"
        />
      ))}
    </svg>
  );
}

export function Section({
  title,
  done,
  children,
}: {
  title: string;
  /** Shows a check mark next to the title (setup steps). */
  done?: boolean;
  children: ReactNode;
}) {
  return (
    <section className="section">
      <h2>
        {title}
        {done && (
          <span className="step-done" aria-label="done">
            ✓
          </span>
        )}
      </h2>
      <div className="card">{children}</div>
    </section>
  );
}

export function Row({
  label,
  description,
  stacked = false,
  children,
}: {
  label: string;
  description?: string;
  /** Controls on their own line below the text, for rows with several of them. */
  stacked?: boolean;
  children: ReactNode;
}) {
  return (
    <div className={stacked ? "row row-stacked" : "row"}>
      <div className="row-text">
        <span className="row-label">{label}</span>
        {description && <span className="row-description">{description}</span>}
      </div>
      <div className="row-control">{children}</div>
    </div>
  );
}

export function Toggle({
  checked,
  disabled,
  onChange,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <input
      type="checkbox"
      role="switch"
      className="switch"
      checked={checked}
      disabled={disabled}
      onChange={(event) => onChange(event.target.checked)}
    />
  );
}

const PERMISSION_LABEL: Record<PermissionState, string> = {
  granted: "Allowed",
  denied: "Not allowed",
  restricted: "Blocked by your organisation",
  notDetermined: "Not asked yet",
  unsupported: "Not needed here",
};

export function PermissionRow({
  name,
  description,
  state,
  onRequest,
  onOpenSettings,
}: {
  name: string;
  description: string;
  state: PermissionState;
  onRequest: () => void;
  onOpenSettings: () => void;
}) {
  const ok = isAllowed(state);
  return (
    <Row label={name} description={description}>
      <span className={`pill-label ${ok ? "is-ok" : "is-missing"}`}>
        {PERMISSION_LABEL[state]}
      </span>
      {state === "notDetermined" && (
        <button type="button" onClick={onRequest}>
          Allow…
        </button>
      )}
      {state === "denied" && name === "Accessibility" && (
        <button type="button" onClick={onRequest}>
          Allow…
        </button>
      )}
      {(state === "denied" || state === "restricted") && (
        <button type="button" onClick={onOpenSettings}>
          Open Settings
        </button>
      )}
    </Row>
  );
}

export function LanguageSelect({
  value,
  onChange,
}: {
  value: Language;
  onChange: (language: Language) => void;
}) {
  return (
    <select
      value={value}
      onChange={(event) => onChange(event.target.value as Language)}
    >
      {LANGUAGES.map((language) => (
        <option key={language.code} value={language.code}>
          {language.name}
        </option>
      ))}
    </select>
  );
}

/** The microphone and Accessibility rows, with what each permission is for. */
export function PermissionRows({
  permissions,
  run,
  microphone,
  accessibility,
}: {
  permissions: Permissions;
  run: (action: Promise<unknown>) => void;
  microphone: string;
  accessibility: string;
}) {
  return (
    <>
      <PermissionRow
        name="Microphone"
        description={microphone}
        state={permissions.microphone}
        onRequest={() => run(api.requestMicrophoneAccess())}
        onOpenSettings={() => run(api.openPrivacySettings("microphone"))}
      />
      <PermissionRow
        name="Accessibility"
        description={accessibility}
        state={permissions.accessibility}
        onRequest={() => run(api.requestAccessibilityAccess())}
        onOpenSettings={() => run(api.openPrivacySettings("accessibility"))}
      />
    </>
  );
}

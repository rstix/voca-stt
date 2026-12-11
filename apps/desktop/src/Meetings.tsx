// The Meetings page: record a meeting, then read who said what. Rust records, transcribes and
// stores the meetings; this page shows them and passes on what the user does.

import { useEffect, useState } from "react";

import { api, errorMessage, useVocaEvent } from "./api";
import { LanguageSelect, Row, Section } from "./components";
import {
  clock,
  meetingCost,
  meetingDate,
  meetingLength,
  statusLabel,
} from "./meetingFormat";
import type {
  Language,
  LiveMeeting,
  Meeting,
  MeetingDetail,
  MeetingList,
  Speaker,
} from "./types";

interface Props {
  language: Language;
  onLanguageChange: (language: Language) => void;
}

export function Meetings({ language, onLanguageChange }: Props) {
  const [list, setList] = useState<MeetingList | null>(null);
  // When the list arrived: the recording's clock runs on from there.
  const [listAt, setListAt] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [openId, setOpenId] = useState<number | null>(null);
  const [starting, setStarting] = useState(false);

  const show = (next: MeetingList) => {
    setList(next);
    setListAt(Date.now());
  };
  useEffect(() => {
    api
      .listMeetings()
      .then(show)
      .catch((reason: unknown) => setError(errorMessage(reason)));
  }, []);
  useVocaEvent("voca://meetings", show);

  const run = async (action: Promise<unknown>) => {
    try {
      await action;
      setError(null);
    } catch (reason) {
      setError(errorMessage(reason));
    }
  };

  if (openId !== null) {
    return <MeetingView id={openId} onClose={() => setOpenId(null)} />;
  }
  if (!list) {
    return error ? <p className="banner banner-error">{error}</p> : null;
  }

  const recording = list.recording;
  // An error from this page is newer than one from the menu bar.
  const shownError = error ?? list.error;

  return (
    <>
      {shownError && <p className="banner banner-error">{shownError}</p>}
      <Section title="Record a meeting">
        {recording ? (
          <RecordingRow
            live={recording}
            since={listAt}
            onPause={() =>
              run(recording.paused ? api.resumeMeeting() : api.pauseMeeting())
            }
            onStop={() => void run(api.stopMeeting())}
          />
        ) : (
          <>
            <Row
              label="Language"
              description="The language spoken in the meeting (also used for dictation)."
            >
              <LanguageSelect value={language} onChange={onLanguageChange} />
            </Row>
            <Row
              label="Meeting notes"
              description="Records your microphone and your Mac's audio (the others in a call) until you stop it; you can pause in between. Then Transcribe writes down who said what. Let everyone know you're recording."
            >
              <button
                type="button"
                className="primary"
                disabled={starting}
                onClick={() => {
                  setStarting(true);
                  void run(api.startMeeting()).finally(() =>
                    setStarting(false),
                  );
                }}
              >
                {starting ? "Starting…" : "Start recording"}
              </button>
            </Row>
          </>
        )}
      </Section>

      <Section title="Meetings">
        {list.meetings.length === 0 ? (
          <p className="empty">Your meeting notes will show up here.</p>
        ) : (
          <ul className="meetings">
            {list.meetings.map((meeting) => (
              <MeetingRow
                key={meeting.id}
                meeting={meeting}
                onOpen={() => setOpenId(meeting.id)}
                onTranscribe={() => void run(api.transcribeMeeting(meeting.id))}
                onDelete={() => void run(api.deleteMeeting(meeting.id))}
              />
            ))}
          </ul>
        )}
      </Section>
      <p className="page-note">
        Recordings stay on this Mac until they are transcribed (then they are
        deleted) or you delete them. Only transcribing costs money. Transcripts
        stay until you delete them.
      </p>
    </>
  );
}

function RecordingRow({
  live,
  since,
  onPause,
  onStop,
}: {
  live: LiveMeeting;
  /** When `live` was received. */
  since: number;
  onPause: () => Promise<unknown>;
  onStop: () => void;
}) {
  const now = useNow();
  const [busy, setBusy] = useState(false);
  const running = live.paused || now === null ? 0 : (now - since) / 1000;
  const elapsed = live.seconds + Math.max(0, running);
  return (
    <Row
      label={`${live.paused ? "Paused" : "Recording"} · ${clock(elapsed)}`}
      description={
        live.paused
          ? "Nothing is recorded while paused, and the microphone is off."
          : "Stop when the meeting ends. The menu bar shows the time while recording."
      }
    >
      {!live.paused && <span className="recording-dot" aria-hidden />}
      <button
        type="button"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          void onPause().finally(() => setBusy(false));
        }}
      >
        {live.paused ? "Resume" : "Pause"}
      </button>
      <button type="button" className="primary" onClick={onStop}>
        Stop
      </button>
    </Row>
  );
}

function MeetingRow({
  meeting,
  onOpen,
  onTranscribe,
  onDelete,
}: {
  meeting: Meeting;
  onOpen: () => void;
  onTranscribe: () => void;
  onDelete: () => void;
}) {
  const { status } = meeting;
  const waiting = status.state === "recorded";
  const canTranscribe =
    waiting || status.state === "failed" || status.state === "interrupted";
  const label = statusLabel(meeting);
  const details = [
    status.state === "recording"
      ? null
      : meetingLength(meeting.durationSeconds),
    meeting.language.toUpperCase(),
    meeting.costUsd === null ? null : meetingCost(meeting.costUsd),
    label || null,
  ].filter(Boolean);

  return (
    <li>
      <div className="meeting-text">
        {status.state === "done" ? (
          <button type="button" className="link meeting-title" onClick={onOpen}>
            {meetingDate(meeting.startedAtMs)}
          </button>
        ) : (
          <span className="meeting-title">
            {meetingDate(meeting.startedAtMs)}
          </span>
        )}
        <span className="row-description">{details.join(" · ")}</span>
        {status.state === "failed" && (
          <span className="row-error">{status.message}</span>
        )}
        {meeting.note && (
          <span className="row-description meeting-note">{meeting.note}</span>
        )}
      </div>
      <div className="row-control">
        {status.state === "done" && (
          <button type="button" onClick={onOpen}>
            Open
          </button>
        )}
        {canTranscribe && (
          <button
            type="button"
            className={waiting ? "primary" : undefined}
            onClick={onTranscribe}
          >
            Transcribe
          </button>
        )}
        {canTranscribe && <ConfirmButton onConfirm={onDelete} />}
      </div>
    </li>
  );
}

function MeetingView({ id, onClose }: { id: number; onClose: () => void }) {
  const [detail, setDetail] = useState<MeetingDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [savedTo, setSavedTo] = useState<string | null>(null);

  useEffect(() => {
    api
      .getMeeting(id)
      .then(setDetail)
      .catch((reason: unknown) => setError(errorMessage(reason)));
  }, [id]);
  // Deleted (say, from another window): back to the list.
  useVocaEvent("voca://meetings", (list) => {
    if (!list.meetings.some((meeting) => meeting.id === id)) onClose();
  });
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [copied]);

  const run = async (action: Promise<unknown>) => {
    try {
      await action;
      setError(null);
      return true;
    } catch (reason) {
      setError(errorMessage(reason));
      return false;
    }
  };

  const names = new Map(
    detail?.speakers.map((speaker) => [speaker.key, speaker.name]),
  );

  return (
    <>
      <div className="meeting-header">
        <button type="button" className="link" onClick={onClose}>
          ← All meetings
        </button>
        {detail && (
          <div className="meeting-actions">
            <button
              type="button"
              onClick={() =>
                void run(api.copyMeeting(id)).then((ok) => setCopied(ok))
              }
            >
              {copied ? "Copied" : "Copy transcript"}
            </button>
            {detail.meeting.hasRecording && (
              <button
                type="button"
                onClick={() => {
                  setSavedTo(null);
                  api
                    .saveMeetingRecording(id)
                    .then((path) => {
                      setSavedTo(path);
                      setError(null);
                    })
                    .catch((reason: unknown) => setError(errorMessage(reason)));
                }}
              >
                Save recording
              </button>
            )}
            <ConfirmButton onConfirm={() => void run(api.deleteMeeting(id))} />
          </div>
        )}
      </div>
      {error && <p className="banner banner-error">{error}</p>}
      {savedTo && <p className="banner">Recording saved to {savedTo}</p>}
      {detail && (
        <>
          <h1 className="meeting-heading">
            {meetingDate(detail.meeting.startedAtMs)}
          </h1>
          <p className="subtle meeting-subtitle">
            {[
              meetingLength(detail.meeting.durationSeconds),
              detail.meeting.language.toUpperCase(),
              detail.meeting.costUsd === null
                ? null
                : `transcribing cost ${meetingCost(detail.meeting.costUsd)}`,
              `ID ${detail.meeting.id}`,
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
          {detail.meeting.note && (
            <p className="banner meeting-note">{detail.meeting.note}</p>
          )}

          {detail.speakers.length > 0 && (
            <Section title="Speakers">
              {detail.speakers.map((speaker) => (
                <SpeakerName
                  // Remounts with the saved name after each change.
                  key={`${speaker.key}:${speaker.name}`}
                  speaker={speaker}
                  onRename={(name) =>
                    void run(
                      api.renameSpeaker(id, speaker.key, name).then(setDetail),
                    )
                  }
                />
              ))}
            </Section>
          )}

          <Section title="Transcript">
            {detail.paragraphs.length === 0 ? (
              <p className="empty">
                Nothing was said, or nothing was understood.
              </p>
            ) : (
              <div className="transcript">
                {detail.paragraphs.map((paragraph, index) => (
                  <p key={index}>
                    <span className="transcript-speaker">
                      {names.get(paragraph.speaker) ?? paragraph.speaker}
                    </span>
                    <span className="transcript-time">{paragraph.time}</span>
                    <br />
                    {paragraph.text}
                  </p>
                ))}
              </div>
            )}
          </Section>
        </>
      )}
    </>
  );
}

/** A speaker's name, edited in place. Saved on Enter or when leaving the field. */
function SpeakerName({
  speaker,
  onRename,
}: {
  speaker: Speaker;
  onRename: (name: string) => void;
}) {
  const [name, setName] = useState(speaker.name);
  const save = () => {
    if (name.trim() !== speaker.name) onRename(name);
  };
  return (
    <Row
      label={speaker.name}
      description="Leave empty to go back to the number."
    >
      <input
        className="text-input"
        value={name}
        maxLength={60}
        spellCheck={false}
        aria-label={`Name for ${speaker.name}`}
        onChange={(event) => setName(event.target.value)}
        onBlur={save}
        onKeyDown={(event) => {
          if (event.key === "Enter") save();
        }}
      />
    </Row>
  );
}

/** "Delete", then "Delete for good?" for a few seconds, so one stray click can't delete. */
function ConfirmButton({ onConfirm }: { onConfirm: () => void }) {
  const [asking, setAsking] = useState(false);
  useEffect(() => {
    if (!asking) return;
    const timer = setTimeout(() => setAsking(false), 3000);
    return () => clearTimeout(timer);
  }, [asking]);
  return (
    <button
      type="button"
      className="danger"
      onClick={() => {
        if (asking) onConfirm();
        setAsking(!asking);
      }}
    >
      {asking ? "Delete for good?" : "Delete"}
    </button>
  );
}

/** The current time, updated every second; null until the first tick. */
function useNow(): number | null {
  const [now, setNow] = useState<number | null>(null);
  useEffect(() => {
    const tick = () => setNow(Date.now());
    const first = setTimeout(tick, 0);
    const timer = setInterval(tick, 1000);
    return () => {
      clearTimeout(first);
      clearInterval(timer);
    };
  }, []);
  return now;
}

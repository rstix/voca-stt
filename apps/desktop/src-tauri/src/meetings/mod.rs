//! Meeting notes: Voca records a whole meeting, started and stopped from the menu bar or the
//! Meetings page, then the Voca server transcribes it with who said what.
//!
//! - `model`: meetings and transcripts, and the rules for them (pure, unit-tested).
//! - `store`: the meetings folder on disk.
//! - `recorder`: the microphone and the Mac's own audio (macOS), written to disk while the
//!   meeting goes on.
//! - `flac`: packs a recording for upload.
//!
//! The audio goes to disk as it is recorded, so quitting (or a crash) keeps it: the meeting then
//! shows as interrupted and can still be transcribed. Once the transcript is saved, the audio is
//! deleted. One meeting records at a time; others can be transcribing meanwhile.
//!
//! Every change to a meeting's files happens while holding `Meetings::changes`, one at a time.
//! It is never held while waiting for the main thread.

mod flac;
mod model;
mod recorder;
mod store;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use model::{MAX_MEETING, MIN_MEETING, Meeting, Paragraph, Speaker, Status};
pub use model::{MeetingId, Segment, timestamp};
use recorder::Recorder;
use store::Store;

use crate::{
    app_state,
    audio::ErrorHandler,
    insert,
    permissions::{self, PermissionState},
    transcribe, tray,
};

/// Sent to the web UI with a [`MeetingList`] whenever a meeting changes.
pub const EVENT: &str = "voca://meetings";

const GONE: &str = "That meeting no longer exists.";

pub struct Meetings {
    store: Store,
    changes: Mutex<()>,
    /// Who is recording. Only held briefly (the menu bar reads it on the main thread).
    live: Mutex<Live>,
}

#[derive(Default)]
struct Live {
    recording: Option<Recording>,
    /// How many meetings are being transcribed.
    transcribing: usize,
    /// Why the last attempt to start a meeting failed, for the Meetings page.
    error: Option<String>,
}

struct Recording {
    id: MeetingId,
    started: Instant,
    recorder: Recorder,
}

/// The Meetings page's list.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingList {
    meetings: Vec<Meeting>,
    error: Option<String>,
}

/// One meeting, with its transcript for reading.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    meeting: Meeting,
    speakers: Vec<Speaker>,
    paragraphs: Vec<Paragraph>,
}

impl Meetings {
    /// Meetings live in `dir`. Work that was going on when Voca last quit is marked as stopped.
    pub fn new(dir: PathBuf) -> Meetings {
        let meetings = Meetings {
            store: Store::new(dir),
            changes: Mutex::new(()),
            live: Mutex::new(Live::default()),
        };
        meetings.recover();
        meetings
    }

    fn recover(&self) {
        let held = self.changes.lock().unwrap();
        for meeting in self.store.list() {
            self.store.delete_upload(meeting.id);
            let status = meeting.status.clone().recovered();
            if status == meeting.status {
                continue;
            }
            log::info!(
                "Meeting {} was {:?} when Voca quit",
                meeting.id,
                meeting.status
            );
            let seconds = self.store.recorded_seconds(meeting.id);
            let result = self.modify(&held, meeting.id, |meeting| {
                if meeting.status == Status::Recording {
                    meeting.duration_seconds = seconds;
                }
                meeting.status = status;
            });
            if let Err(err) = result {
                log::warn!("Couldn't update meeting {}: {err}", meeting.id);
            }
        }
    }

    /// When the meeting being recorded started, if one is.
    pub fn recording_since(&self) -> Option<Instant> {
        let live = self.live.lock().unwrap();
        live.recording.as_ref().map(|recording| recording.started)
    }

    /// Whether any meeting is being transcribed.
    pub fn transcribing(&self) -> bool {
        self.live.lock().unwrap().transcribing > 0
    }

    /// Loads, changes and saves a meeting. `_held` shows that `changes` is locked.
    fn modify(
        &self,
        _held: &MutexGuard<'_, ()>,
        id: MeetingId,
        change: impl FnOnce(&mut Meeting),
    ) -> Result<Meeting, String> {
        let mut meeting = self.store.load(id).ok_or(GONE)?;
        change(&mut meeting);
        self.store.save(&meeting)?;
        Ok(meeting)
    }

    fn detail(&self, meeting: Meeting) -> Detail {
        let transcript = self.store.load_transcript(meeting.id);
        let (speakers, paragraphs) = transcript.map_or_else(Default::default, |transcript| {
            (
                model::speakers(&transcript, &meeting.speaker_names),
                model::paragraphs(&transcript),
            )
        });
        Detail {
            meeting,
            speakers,
            paragraphs,
        }
    }
}

/// Starts recording a meeting from the microphone, in the current dictation language.
///
/// Waits until the microphone is open. Don't call this on the main thread.
pub fn start(app: &AppHandle) -> Result<MeetingId, String> {
    let meetings = app.state::<Meetings>();
    let result = start_recording(app, &meetings);
    match &result {
        Ok(id) => log::info!("Meeting {id} started"),
        Err(err) => log::warn!("Couldn't start meeting notes: {err}"),
    }
    meetings.live.lock().unwrap().error = result.as_ref().err().cloned();
    announce(app);
    result
}

fn start_recording(app: &AppHandle, meetings: &Meetings) -> Result<MeetingId, String> {
    let held = meetings.changes.lock().unwrap();
    if meetings.live.lock().unwrap().recording.is_some() {
        return Err("A meeting is already being recorded.".to_string());
    }
    if let PermissionState::Denied | PermissionState::Restricted = permissions::microphone() {
        return Err("Microphone access is off. Allow it in Voca Settings → Permissions.".into());
    }
    let meeting = meetings.store.create(now_ms(), app_state::language(app))?;
    let id = meeting.id;
    let handle = app.clone();
    let on_error: ErrorHandler = Arc::new(move |message| {
        // On its own thread: stopping waits for the recording thread, which may be this one.
        let app = handle.clone();
        thread::spawn(move || stop(&app, Some(id), Some(message)));
    });
    // The Mac's own audio (the others in a call) can only be recorded on macOS.
    let system = meetings.store.system_path(id);
    let computer_audio = cfg!(target_os = "macos").then_some(system.as_path());
    let started = match Recorder::start(&meetings.store.mic_path(id), computer_audio, on_error) {
        Ok(started) => started,
        Err(message) => {
            let _ = meetings.store.delete(id);
            return Err(message);
        }
    };
    let recorder = started.recorder;
    if let Some(problem) = started.computer_audio_problem {
        let _ = std::fs::remove_file(&system);
        let note = format!("Only your microphone was recorded. {problem}");
        if let Err(err) = meetings.modify(&held, id, |meeting| meeting.note = Some(note)) {
            log::warn!("Couldn't save meeting {id}: {err}");
        }
    }
    meetings.live.lock().unwrap().recording = Some(Recording {
        id,
        started: Instant::now(),
        recorder,
    });
    keep_time(app, id);
    Ok(id)
}

/// Updates the menu bar clock every second, and stops the meeting at the maximum length.
fn keep_time(app: &AppHandle, id: MeetingId) {
    let app = app.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            let meetings = app.state::<Meetings>();
            let elapsed = match &meetings.live.lock().unwrap().recording {
                Some(recording) if recording.id == id => recording.started.elapsed(),
                _ => return,
            };
            if elapsed >= MAX_MEETING {
                log::warn!("Meeting {id} reached the {MAX_MEETING:?} limit; stopping");
                stop(&app, Some(id), None);
                return;
            }
            tray::refresh_title(&app);
        }
    });
}

/// Stops the meeting being recorded and sends it to be transcribed. With `only`, stops only that
/// meeting (a late stop for an earlier one does nothing). `problem` is why recording had to stop,
/// if it wasn't the user.
///
/// Waits for the recording to be saved. Don't call this on the main thread.
pub fn stop(app: &AppHandle, only: Option<MeetingId>, problem: Option<String>) {
    let meetings = app.state::<Meetings>();
    let held = meetings.changes.lock().unwrap();
    let recording = {
        let mut live = meetings.live.lock().unwrap();
        match &live.recording {
            Some(recording) if only.is_none_or(|id| id == recording.id) => live.recording.take(),
            _ => None,
        }
    };
    let Some(Recording {
        id,
        started,
        recorder,
    }) = recording
    else {
        return;
    };
    let problem = match (problem, recorder.stop()) {
        (Some(problem), _) | (None, Err(problem)) => Some(problem),
        (None, Ok(())) => None,
    };
    let seconds = meetings.store.recorded_seconds(id);
    log::info!(
        "Meeting {id} stopped after {:.1} minutes",
        started.elapsed().as_secs_f64() / 60.0
    );

    let transcribe = problem.is_none();
    if seconds < MIN_MEETING.as_secs_f64() {
        log::info!("Meeting {id} was too short to keep");
        if let Err(err) = meetings.store.delete(id) {
            log::warn!("{err}");
        }
        // Nothing to show on the Meetings page, except why it stopped.
        meetings.live.lock().unwrap().error = problem;
    } else {
        let status = match problem {
            Some(problem) => Status::Failed {
                message: format!(
                    "{}. What was recorded until then is kept.",
                    problem.trim_end_matches('.')
                ),
            },
            None => Status::Transcribing,
        };
        let saved = meetings.modify(&held, id, |meeting| {
            meeting.duration_seconds = seconds;
            meeting.status = status;
        });
        match saved {
            Ok(_) if transcribe => send_for_transcription(app, id),
            Ok(_) => {}
            Err(err) => log::warn!("Couldn't save meeting {id}: {err}"),
        }
    }
    drop(held);
    announce(app);
}

/// Voca is quitting: stops recording and keeps the audio. The meeting shows as interrupted, and
/// can be transcribed after the next start.
pub fn shut_down(app: &AppHandle) {
    let meetings = app.state::<Meetings>();
    let held = meetings.changes.lock().unwrap();
    let recording = meetings.live.lock().unwrap().recording.take();
    if let Some(recording) = recording {
        let id = recording.id;
        if let Err(err) = recording.recorder.stop() {
            log::warn!("Meeting {id}: {err}");
        }
        let seconds = meetings.store.recorded_seconds(id);
        let _ = meetings.modify(&held, id, |meeting| {
            meeting.duration_seconds = seconds;
            meeting.status = Status::Interrupted;
        });
        log::info!("Meeting {id} stopped because Voca is quitting");
    }
}

/// Sends a meeting whose transcription failed (or was interrupted) again.
pub fn transcribe_again(app: &AppHandle, id: MeetingId) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    {
        let held = meetings.changes.lock().unwrap();
        let meeting = meetings.store.load(id).ok_or(GONE)?;
        if !meeting.status.can_transcribe() {
            return Err("This meeting is already transcribed, or still in progress.".into());
        }
        meetings.modify(&held, id, |meeting| meeting.status = Status::Transcribing)?;
        send_for_transcription(app, id);
    }
    announce(app);
    Ok(())
}

/// Transcribes a meeting in the background. Its status must already be Transcribing.
fn send_for_transcription(app: &AppHandle, id: MeetingId) {
    app.state::<Meetings>().live.lock().unwrap().transcribing += 1;
    let app = app.clone();
    thread::spawn(move || {
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            transcribe_meeting(&app, id)
        }))
        .unwrap_or_else(|_| Err("Something went wrong inside Voca. Try again.".to_string()));

        let meetings = app.state::<Meetings>();
        let held = meetings.changes.lock().unwrap();
        let (status, note) = match result {
            Ok((segments, note)) => {
                log::info!(
                    "Meeting {id} transcribed ({segments} segments) in {} s",
                    started.elapsed().as_secs()
                );
                // The transcript is saved, so the recording can go.
                meetings.store.delete_audio(id);
                (Status::Done, note)
            }
            Err(message) => {
                log::warn!("Meeting {id} couldn't be transcribed: {message}");
                (Status::Failed { message }, None)
            }
        };
        let saved = meetings.modify(&held, id, |meeting| {
            meeting.status = status;
            meeting.note = note.or(meeting.note.take());
        });
        if let Err(err) = saved {
            log::warn!("Couldn't save meeting {id}: {err}");
        }
        meetings.live.lock().unwrap().transcribing -= 1;
        drop(held);
        announce(&app);
    });
}

/// Packs, uploads and saves the transcript. Returns how many segments it has, and a note for the
/// meeting if the Mac's audio was silent.
fn transcribe_meeting(app: &AppHandle, id: MeetingId) -> Result<(usize, Option<String>), String> {
    let meetings = app.state::<Meetings>();
    let meeting = meetings.store.load(id).ok_or(GONE)?;
    let (inputs, note) = channels(&meetings.store, id)?;
    let upload = meetings.store.upload_path(id);
    let result = flac::encode(&inputs, &upload).and_then(|encoded| {
        if encoded.peak_dbfs < transcribe::SILENCE_DBFS {
            return Err(
                "No sound from the mic during the meeting. Check Voca's microphone \
                        permission and the input volume."
                    .to_string(),
            );
        }
        let server = app_state::server(app);
        transcribe::transcribe_meeting(&upload, meeting.language, &server)
    });
    meetings.store.delete_upload(id);
    let transcript = model::Transcript {
        channels: inputs.len() as u8,
        segments: result?,
    };
    meetings.store.save_transcript(id, &transcript)?;
    Ok((transcript.segments.len(), note))
}

/// The recordings to send: the microphone, and the Mac's audio if it has any sound. Silent, it
/// would only mislabel everyone as "You"; that usually means macOS didn't allow recording it.
fn channels(store: &Store, id: MeetingId) -> Result<(Vec<PathBuf>, Option<String>), String> {
    let mut inputs = vec![store.mic_path(id)];
    let system = store.system_path(id);
    if !system.exists() {
        return Ok((inputs, None));
    }
    if flac::peak_dbfs(&system)? < transcribe::SILENCE_DBFS {
        log::info!("Meeting {id}: the Mac's audio was silent; sending the microphone only");
        let note = "Only the microphone had sound. If this was a call, allow Voca to record your \
                    Mac's audio in System Settings → Privacy & Security → Screen & System Audio \
                    Recording.";
        return Ok((inputs, Some(note.to_string())));
    }
    inputs.push(system);
    Ok((inputs, None))
}

/// Deletes a meeting, its transcript and any recording kept.
pub fn delete(app: &AppHandle, id: MeetingId) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    {
        let _held = meetings.changes.lock().unwrap();
        let meeting = meetings.store.load(id).ok_or(GONE)?;
        if !meeting.status.can_delete() {
            return Err(if meeting.status == Status::Recording {
                "Stop the recording first.".into()
            } else {
                "Wait until the meeting is transcribed.".into()
            });
        }
        meetings.store.delete(id)?;
    }
    log::info!("Meeting {id} deleted");
    announce(app);
    Ok(())
}

pub fn list(app: &AppHandle) -> MeetingList {
    let meetings = app.state::<Meetings>();
    MeetingList {
        meetings: meetings.store.list(),
        error: meetings.live.lock().unwrap().error.clone(),
    }
}

pub fn detail(app: &AppHandle, id: MeetingId) -> Result<Detail, String> {
    let meetings = app.state::<Meetings>();
    let meeting = meetings.store.load(id).ok_or(GONE)?;
    Ok(meetings.detail(meeting))
}

/// Names a speaker (an empty name goes back to "Speaker N"). Returns the updated meeting.
pub fn rename_speaker(
    app: &AppHandle,
    id: MeetingId,
    key: &str,
    name: &str,
) -> Result<Detail, String> {
    let meetings = app.state::<Meetings>();
    let held = meetings.changes.lock().unwrap();
    let transcript = meetings
        .store
        .load_transcript(id)
        .ok_or("This meeting has no transcript yet.")?;
    let mut meeting = meetings.store.load(id).ok_or(GONE)?;
    model::rename_speaker(&mut meeting, &transcript, key, name)?;
    let meeting = meetings.modify(&held, id, |saved| {
        saved.speaker_names = meeting.speaker_names
    })?;
    Ok(meetings.detail(meeting))
}

/// Copies the transcript as plain text, with speaker names and times.
pub fn copy(app: &AppHandle, id: MeetingId) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    let meeting = meetings.store.load(id).ok_or(GONE)?;
    let transcript = meetings
        .store
        .load_transcript(id)
        .ok_or("This meeting has no transcript yet.")?;
    insert::copy_text(&model::plain_text(&transcript, &meeting.speaker_names))
}

/// Tells the Meetings page and the menu bar that something changed.
fn announce(app: &AppHandle) {
    let _ = app.emit(EVENT, list(app));
    tray::refresh(app);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

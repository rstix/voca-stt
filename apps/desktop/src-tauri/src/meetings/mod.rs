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
//! shows as interrupted and can still be transcribed. A meeting can be paused while recording.
//! Once stopped, it waits on this Mac until the person transcribes it (transcribing is what
//! costs money) or deletes it. Once the transcript is saved, the audio is deleted. One meeting
//! records at a time; others can be transcribing meanwhile.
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

use model::{Clock, MAX_MEETING, MIN_MEETING, Meeting, Paragraph, Speaker, Status};
pub use model::{MeetingId, Segment, timestamp};
use recorder::{NoteHandler, Recorder};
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
/// The Mac's audio is only sent with this much sound in it: one notification sound isn't a call.
const MIN_MAC_AUDIO_SECONDS: f64 = 3.0;
const SILENT_MAC_AUDIO: &str = "Your Mac's audio was silent, so the meeting was transcribed from \
     your microphone alone. If this was a call, allow Voca to record your Mac's audio in System \
     Settings → Privacy & Security → Screen & System Audio Recording.";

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
    clock: Clock,
    recorder: Recorder,
}

/// The meeting being recorded, for the menu bar and the Meetings page.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveMeeting {
    pub id: MeetingId,
    /// Recorded so far, pauses left out.
    pub seconds: f64,
    pub paused: bool,
}

/// The Meetings page's list.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingList {
    meetings: Vec<Meeting>,
    /// The meeting being recorded, if one is.
    recording: Option<LiveMeeting>,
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

    /// The meeting being recorded, if one is.
    pub fn recording(&self) -> Option<LiveMeeting> {
        let live = self.live.lock().unwrap();
        live.recording.as_ref().map(|recording| LiveMeeting {
            id: recording.id,
            seconds: recording.clock.elapsed(Instant::now()).as_secs_f64(),
            paused: recording.clock.paused(),
        })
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
            model::view(&transcript, &meeting.speaker_names)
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
    let _held = meetings.changes.lock().unwrap();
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
    let handle = app.clone();
    let on_note: NoteHandler = Arc::new(move |note| {
        // On its own thread: adding a note waits for `changes`, which may be held right now.
        let app = handle.clone();
        thread::spawn(move || add_note(&app, id, note));
    });
    // The Mac's own audio (the others in a call) can only be recorded on macOS.
    let computer_audio = cfg!(target_os = "macos").then(|| meetings.store.system_path(id));
    let mic = meetings.store.mic_path(id);
    let choice = app_state::microphone(app);
    let recorder = match Recorder::start(choice, &mic, computer_audio, on_error, on_note) {
        Ok(recorder) => recorder,
        Err(message) => {
            let _ = meetings.store.delete(id);
            return Err(message);
        }
    };
    meetings.live.lock().unwrap().recording = Some(Recording {
        id,
        clock: Clock::start(Instant::now()),
        recorder,
    });
    keep_time(app, id);
    Ok(id)
}

/// Adds a note about a meeting's recording (say, the Mac's audio couldn't be recorded).
fn add_note(app: &AppHandle, id: MeetingId, note: String) {
    let meetings = app.state::<Meetings>();
    {
        let held = meetings.changes.lock().unwrap();
        let added = meetings.modify(&held, id, |meeting| {
            meeting.note = model::with_note(meeting.note.take(), Some(note));
        });
        if let Err(err) = added {
            log::warn!("Couldn't add a note to meeting {id}: {err}");
        }
    }
    announce(app);
}

/// Pauses the meeting being recorded: nothing is recorded, and the microphone is off, until it
/// is resumed. Don't call this on the main thread.
pub fn pause(app: &AppHandle) -> Result<(), String> {
    set_paused(app, true)
}

/// Resumes a paused meeting. Don't call this on the main thread.
pub fn resume(app: &AppHandle) -> Result<(), String> {
    set_paused(app, false)
}

fn set_paused(app: &AppHandle, pause: bool) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    let result = (|| {
        // Not at the same time as starting or stopping, which hold `changes` too.
        let _held = meetings.changes.lock().unwrap();
        // `live` isn't held while the recording thread answers (resuming can take a few seconds
        // for a Bluetooth microphone): the menu bar reads it on the main thread.
        let control = {
            let live = meetings.live.lock().unwrap();
            let recording = live
                .recording
                .as_ref()
                .ok_or("No meeting is being recorded.")?;
            if recording.clock.paused() == pause {
                return Ok(());
            }
            recording.recorder.control()
        };
        let at = Instant::now();
        if pause {
            control.pause()?;
        } else {
            control.resume()?;
        }
        if let Some(recording) = &mut meetings.live.lock().unwrap().recording {
            if pause {
                recording.clock.pause(at);
            } else {
                recording.clock.resume(Instant::now());
            }
        }
        log::info!("Meeting {}", if pause { "paused" } else { "resumed" });
        Ok(())
    })();
    meetings.live.lock().unwrap().error = result.as_ref().err().cloned();
    announce(app);
    result
}

/// Updates the menu bar clock every second, and stops the meeting at the maximum length.
fn keep_time(app: &AppHandle, id: MeetingId) {
    let app = app.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            let meetings = app.state::<Meetings>();
            let elapsed = match &meetings.live.lock().unwrap().recording {
                Some(recording) if recording.id == id => recording.clock.elapsed(Instant::now()),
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

/// Stops the meeting being recorded. It then waits on this Mac until the person transcribes or
/// deletes it. With `only`, stops only that meeting (a late stop for an earlier one does
/// nothing). `problem` is why recording had to stop, if it wasn't the user.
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
        clock,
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
        "Meeting {id} stopped after {:.1} minutes of recording",
        clock.elapsed(Instant::now()).as_secs_f64() / 60.0
    );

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
            None => Status::Recorded,
        };
        let saved = meetings.modify(&held, id, |meeting| {
            meeting.duration_seconds = seconds;
            meeting.status = status;
        });
        if let Err(err) = saved {
            log::warn!("Couldn't save meeting {id}: {err}");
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

/// Sends a recorded meeting to be transcribed (also one whose transcription failed, or that was
/// interrupted).
pub fn transcribe(app: &AppHandle, id: MeetingId) -> Result<(), String> {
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
        let (status, note, cost_usd) = match result {
            Ok(done) => {
                log::info!(
                    "Meeting {id} transcribed ({} segments) in {} s",
                    done.segments,
                    started.elapsed().as_secs()
                );
                // The transcript is saved, so the recording can go (unless it is to be kept).
                if !app_state::keep_meeting_audio(&app) {
                    meetings.store.delete_audio(id);
                }
                (Status::Done, done.note, done.cost_usd)
            }
            Err(message) => {
                log::warn!("Meeting {id} couldn't be transcribed: {message}");
                (Status::Failed { message }, None, None)
            }
        };
        let saved = meetings.modify(&held, id, |meeting| {
            meeting.status = status;
            meeting.note = model::with_note(meeting.note.take(), note);
            // Added up, should a meeting ever be transcribed twice.
            if let Some(cost) = cost_usd {
                meeting.cost_usd = Some(meeting.cost_usd.unwrap_or(0.0) + cost);
            }
        });
        if let Err(err) = saved {
            log::warn!("Couldn't save meeting {id}: {err}");
        }
        meetings.live.lock().unwrap().transcribing -= 1;
        drop(held);
        announce(&app);
    });
}

/// A meeting's transcript, saved.
struct Transcribed {
    segments: usize,
    /// For the meeting, if the Mac's audio was silent.
    note: Option<String>,
    /// What transcribing it cost, if the server said.
    cost_usd: Option<f64>,
}

/// Packs, uploads and saves the transcript.
fn transcribe_meeting(app: &AppHandle, id: MeetingId) -> Result<Transcribed, String> {
    let meetings = app.state::<Meetings>();
    let meeting = meetings.store.load(id).ok_or(GONE)?;
    let (inputs, note) = channels(&meetings.store, id);
    let upload = meetings.store.upload_path(id);
    let result = flac::encode(&inputs[0], inputs.get(1).map(PathBuf::as_path), &upload).and_then(
        |encoded| {
            if encoded.peak_dbfs < transcribe::SILENCE_DBFS {
                return Err(
                    "No sound from the mic during the meeting. Check Voca's microphone \
                        permission and the input volume."
                        .to_string(),
                );
            }
            let server = app_state::server(app);
            let result = transcribe::transcribe_meeting(&upload, meeting.language, &server)?;
            Ok((result, encoded.mac_sound))
        },
    );
    meetings.store.delete_upload(id);
    let (result, mac_sound) = result?;
    let transcript = model::Transcript {
        channels: 1,
        you: model::you_speakers(&result.segments, &mac_sound),
        segments: result.segments,
    };
    meetings.store.save_transcript(id, &transcript)?;
    Ok(Transcribed {
        segments: transcript.segments.len(),
        note,
        cost_usd: result.cost_usd,
    })
}

/// The recordings to send (mixed into one): the microphone, and the Mac's audio if it has sound
/// for a few seconds.
/// A (nearly) silent Mac channel would only cost money; it usually means macOS didn't allow
/// recording it, or nothing was playing. If it can't be read, the microphone is sent alone.
fn channels(store: &Store, id: MeetingId) -> (Vec<PathBuf>, Option<String>) {
    let mut inputs = vec![store.mic_path(id)];
    let system = store.system_path(id);
    if !system.exists() {
        return (inputs, None);
    }
    match flac::has_sound(&system, MIN_MAC_AUDIO_SECONDS) {
        Ok(true) => {
            inputs.push(system);
            (inputs, None)
        }
        Ok(false) => {
            log::info!("Meeting {id}: the Mac's audio was silent; sending the microphone only");
            (inputs, Some(SILENT_MAC_AUDIO.to_string()))
        }
        Err(err) => {
            log::warn!("Meeting {id}: {err}; sending the microphone only");
            let note = format!(
                "{err}. The meeting was transcribed from your microphone alone. If this keeps \
                 happening, restart your Mac."
            );
            (inputs, Some(note))
        }
    }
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
    let mut list = meetings.store.list();
    for meeting in &mut list {
        meeting.has_recording = meetings.store.has_audio(meeting.id);
    }
    MeetingList {
        meetings: list,
        recording: meetings.recording(),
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

/// Saves a meeting's recording (the microphone and the Mac's audio, mixed) to the Downloads
/// folder as a sound file, and shows it in Finder. Returns where it went.
pub fn save_recording(app: &AppHandle, id: MeetingId) -> Result<String, String> {
    let meetings = app.state::<Meetings>();
    if !meetings.store.has_audio(id) {
        return Err(
            "This meeting's recording isn't kept anymore: it was deleted when the meeting was \
             transcribed. Turn on \"Keep recordings\" to keep the next ones."
                .into(),
        );
    }
    if meetings
        .recording()
        .is_some_and(|recording| recording.id == id)
    {
        return Err("Stop the meeting first, then save its recording.".into());
    }
    let folder = app
        .path()
        .download_dir()
        .map_err(|err| format!("Couldn't find the Downloads folder: {err}"))?;
    let wav_path = folder.join(format!("Voca meeting {id}.wav"));
    let system = meetings.store.system_path(id);
    let mac = system.exists().then_some(system.as_path());
    flac::write_wav(&meetings.store.mic_path(id), mac, &wav_path)?;
    let saved = compress(&wav_path);
    log::info!("Meeting {id}: recording saved");
    reveal(&saved);
    Ok(saved.display().to_string())
}

/// On macOS, turns the WAV into a much smaller M4A with the system's own converter; keeps the
/// WAV if that fails.
fn compress(wav_path: &std::path::Path) -> PathBuf {
    if !cfg!(target_os = "macos") {
        return wav_path.to_path_buf();
    }
    let m4a = wav_path.with_extension("m4a");
    let converted = std::process::Command::new("/usr/bin/afconvert")
        .args(["-f", "m4af", "-d", "aac"])
        .arg(wav_path)
        .arg(&m4a)
        .status()
        .is_ok_and(|status| status.success());
    if converted {
        let _ = std::fs::remove_file(wav_path);
        m4a
    } else {
        log::warn!("Couldn't convert the recording to M4A; keeping the WAV");
        wav_path.to_path_buf()
    }
}

/// Shows the file in Finder (macOS only).
fn reveal(path: &std::path::Path) {
    if cfg!(target_os = "macos") {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .status();
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Language;
    use std::{fs, path::Path};

    /// `seconds` of a tone at `amplitude` (0: silence), as 16 kHz 16-bit PCM.
    fn write_pcm(path: &Path, seconds: f64, amplitude: f64) {
        let bytes: Vec<u8> = (0..(seconds * 16_000.0) as usize)
            .map(|i| ((i as f64 * 0.05).sin() * amplitude) as i16)
            .flat_map(i16::to_le_bytes)
            .collect();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn the_macs_audio_is_sent_only_when_it_has_sound() {
        let dir = std::env::temp_dir().join(format!("voca-channels-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::new(dir);
        let id = store.create(1, Language::En).unwrap().id;
        let (mic, system) = (store.mic_path(id), store.system_path(id));
        write_pcm(&mic, 5.0, 5_000.0);

        // Recorded without the Mac's audio (not on macOS, or it didn't start).
        assert_eq!(channels(&store, id), (vec![mic.clone()], None));

        // A call: the others talking for a while.
        write_pcm(&system, 5.0, 5_000.0);
        assert_eq!(
            channels(&store, id),
            (vec![mic.clone(), system.clone()], None)
        );

        // Silent: macOS didn't allow it, or nothing was playing. The microphone alone, with a note.
        write_pcm(&system, 5.0, 0.0);
        let (inputs, note) = channels(&store, id);
        assert_eq!(inputs, vec![mic.clone()]);
        assert!(note.unwrap().contains("Screen & System Audio Recording"));

        // Can't be read: still the microphone alone, saying what went wrong.
        fs::remove_file(&system).unwrap();
        fs::create_dir(&system).unwrap();
        let (inputs, note) = channels(&store, id);
        assert_eq!(inputs, vec![mic]);
        assert!(
            note.unwrap()
                .contains("Couldn't read the recording of your Mac's audio")
        );
    }
}

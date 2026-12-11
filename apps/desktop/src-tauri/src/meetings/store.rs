//! Meetings on disk, one folder each (named by the meeting id) in the app's data folder:
//!
//! - `meta.json`: the [`Meeting`] (status, language, speaker names);
//! - `mic.pcm` and `system.pcm`: the microphone and the Mac's own audio (macOS), kept until the
//!   meeting is transcribed (16 kHz, 16-bit mono PCM);
//! - `upload.flac`: the recording packed for the server, only while it is being sent;
//! - `transcript.json`: the [`Transcript`], once there is one.
//!
//! The folders are readable only by the current user.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use super::model::{Meeting, MeetingId, Status, Transcript};
use crate::{settings::Language, storage, wav};

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store { dir }
    }

    fn folder(&self, id: MeetingId) -> PathBuf {
        self.dir.join(id.to_string())
    }

    /// The microphone recording.
    pub fn mic_path(&self, id: MeetingId) -> PathBuf {
        self.folder(id).join("mic.pcm")
    }

    /// The Mac's own audio (the other people in a call).
    pub fn system_path(&self, id: MeetingId) -> PathBuf {
        self.folder(id).join("system.pcm")
    }

    /// The recording packed for upload.
    pub fn upload_path(&self, id: MeetingId) -> PathBuf {
        self.folder(id).join("upload.flac")
    }

    /// Creates the folder of a new meeting that is starting to record.
    pub fn create(&self, started_at_ms: u64, language: Language) -> Result<Meeting, String> {
        create_private_dir(&self.dir)
            .map_err(|err| format!("Couldn't create {}: {err}", self.dir.display()))?;
        // The id is the start time, made unique if another meeting has it.
        let mut id = started_at_ms;
        loop {
            match create_private_dir_new(&self.folder(id)) {
                Ok(()) => break,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => id += 1,
                Err(err) => return Err(format!("Couldn't create a folder for the meeting: {err}")),
            }
        }
        let meeting = Meeting {
            id,
            started_at_ms,
            language,
            duration_seconds: 0.0,
            status: Status::Recording,
            speaker_names: Default::default(),
            note: None,
            cost_usd: None,
            has_recording: false,
        };
        self.save(&meeting)?;
        Ok(meeting)
    }

    pub fn save(&self, meeting: &Meeting) -> Result<(), String> {
        storage::write_json(&self.folder(meeting.id).join("meta.json"), meeting)
    }

    pub fn load(&self, id: MeetingId) -> Option<Meeting> {
        storage::read_json(&self.folder(id).join("meta.json"))
    }

    /// Every meeting, newest first.
    pub fn list(&self) -> Vec<Meeting> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut meetings: Vec<Meeting> = entries
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .filter_map(|id| self.load(id))
            .collect();
        meetings.sort_by_key(|meeting| std::cmp::Reverse(meeting.id));
        meetings
    }

    pub fn save_transcript(&self, id: MeetingId, transcript: &Transcript) -> Result<(), String> {
        storage::write_json(&self.folder(id).join("transcript.json"), transcript)
    }

    pub fn load_transcript(&self, id: MeetingId) -> Option<Transcript> {
        storage::read_json(&self.folder(id).join("transcript.json"))
    }

    /// Whether the meeting's recording is still here.
    pub fn has_audio(&self, id: MeetingId) -> bool {
        self.mic_path(id).exists()
    }

    /// How long the kept recording is.
    pub fn recorded_seconds(&self, id: MeetingId) -> f64 {
        let bytes = fs::metadata(self.mic_path(id)).map_or(0, |metadata| metadata.len());
        bytes as f64 / 2.0 / f64::from(wav::UPLOAD_RATE)
    }

    /// Deletes the recording (the transcript and the meeting stay).
    pub fn delete_audio(&self, id: MeetingId) {
        for path in [
            self.mic_path(id),
            self.system_path(id),
            self.upload_path(id),
        ] {
            remove_file(&path);
        }
    }

    /// Deletes the meeting's packed upload, once it has been sent (or failed to be).
    pub fn delete_upload(&self, id: MeetingId) {
        remove_file(&self.upload_path(id));
    }

    /// Deletes the meeting and everything in its folder.
    pub fn delete(&self, id: MeetingId) -> Result<(), String> {
        match fs::remove_dir_all(self.folder(id)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                Err(format!("Couldn't delete the meeting: {err}"))
            }
            _ => Ok(()),
        }
    }
}

fn remove_file(path: &Path) {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            log::warn!("Couldn't delete {}: {err}", path.display());
        }
        _ => {}
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    dir_builder(true).create(dir)
}

/// Fails with `AlreadyExists` if the folder is already there.
fn create_private_dir_new(dir: &Path) -> io::Result<()> {
    dir_builder(false).create(dir)
}

fn dir_builder(recursive: bool) -> fs::DirBuilder {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meetings::model::Segment;

    fn store(name: &str) -> Store {
        let dir = std::env::temp_dir()
            .join(format!("voca-meetings-test-{}", std::process::id()))
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn meetings_are_saved_listed_and_deleted() {
        let store = store("lifecycle");
        assert!(store.list().is_empty());
        let first = store.create(1_000, Language::Cs).unwrap();
        // Another meeting in the same millisecond gets the next id.
        let second = store.create(1_000, Language::En).unwrap();
        assert_eq!((first.id, second.id), (1_000, 1_001));
        assert_eq!(first.status, Status::Recording);

        let mut done = second.clone();
        done.status = Status::Done;
        store.save(&done).unwrap();
        let transcript = Transcript {
            channels: 1,
            you: Vec::new(),
            segments: vec![Segment {
                start: 0.0,
                end: 1.0,
                channel: 0,
                speaker: 0,
                text: "Hello".into(),
            }],
        };
        store.save_transcript(done.id, &transcript).unwrap();

        assert_eq!(store.list(), vec![done.clone(), first.clone()]);
        assert_eq!(store.load_transcript(done.id), Some(transcript));
        store.delete(first.id).unwrap();
        assert_eq!(store.list(), vec![done]);
    }

    #[test]
    fn recording_length_comes_from_the_audio_kept() {
        let store = store("length");
        let meeting = store.create(5, Language::En).unwrap();
        fs::write(store.mic_path(meeting.id), vec![0_u8; 32_000 * 3]).unwrap();
        assert_eq!(store.recorded_seconds(meeting.id), 3.0);
        store.delete_audio(meeting.id);
        assert!(!store.mic_path(meeting.id).exists());
        assert_eq!(store.recorded_seconds(meeting.id), 0.0);
    }

    #[cfg(unix)]
    #[test]
    fn meeting_folders_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let store = store("private");
        let meeting = store.create(7, Language::En).unwrap();
        let mode = fs::metadata(store.folder(meeting.id))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

//! Meetings as stored on disk, and the rules for them. Nothing here touches the disk, the
//! microphone or the network, so all of it is covered by unit tests.

use std::{collections::BTreeMap, time::Duration};

use serde::{Deserialize, Serialize};

use crate::settings::Language;

/// Identifies a meeting, and names its folder. It is the start time in milliseconds since 1970
/// (one more if two meetings would start in the same millisecond).
pub type MeetingId = u64;

/// Recording stops on its own after this long. The server accepts a little more.
pub const MAX_MEETING: Duration = Duration::from_secs(4 * 60 * 60);
/// Shorter recordings were started by accident and are thrown away.
pub const MIN_MEETING: Duration = Duration::from_secs(2);
/// A new paragraph starts after this long, even if the same person is still talking.
const MAX_PARAGRAPH_SECONDS: f64 = 60.0;
const MAX_NAME_CHARS: usize = 60;
/// How far apart (seconds) the same words can be heard on the two channels and still count as an
/// echo: the speakers' sound reaching the microphone.
const ECHO_SECONDS: f64 = 1.0;
/// Share of a microphone segment's words that must also be heard from the Mac for it to count as
/// an echo.
const ECHO_WORDS: f64 = 0.6;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Recording,
    Transcribing,
    Done,
    /// Transcribing failed, or recording stopped because of a problem. The audio is kept, so it
    /// can be transcribed (again).
    Failed {
        message: String,
    },
    /// Voca quit while recording. What was recorded until then is kept.
    Interrupted,
}

impl Status {
    /// Whether the kept audio can be sent to the server.
    pub fn can_transcribe(&self) -> bool {
        matches!(self, Status::Failed { .. } | Status::Interrupted)
    }

    /// Whether the meeting can be deleted: not while Voca is still working on it.
    pub fn can_delete(&self) -> bool {
        !matches!(self, Status::Recording | Status::Transcribing)
    }

    /// The status of a meeting found when Voca starts: whatever was going on when it quit has
    /// stopped.
    pub fn recovered(self) -> Status {
        match self {
            Status::Recording => Status::Interrupted,
            Status::Transcribing => Status::Failed {
                message: "Voca quit before the transcript arrived. Transcribe it again.".into(),
            },
            other => other,
        }
    }
}

/// A meeting's `meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meeting {
    pub id: MeetingId,
    pub started_at_ms: u64,
    pub language: Language,
    /// Length of the recording, known once it stops.
    pub duration_seconds: f64,
    pub status: Status,
    /// Names given to speakers, by speaker key (see [`speakers`]).
    #[serde(default)]
    pub speaker_names: BTreeMap<String, String>,
    /// Something the person should know about the recording (say, the Mac's audio was missing).
    #[serde(default)]
    pub note: Option<String>,
}

/// What the server heard: who spoke when. Saved as `transcript.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    /// 1: one microphone for everyone. 2: you (channel 0) and everyone else (channel 1).
    pub channels: u8,
    pub segments: Vec<Segment>,
}

/// One stretch of speech, as the server sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub end: f64,
    pub channel: u8,
    /// Who spoke, numbered by the speech service within the channel.
    pub speaker: u32,
    pub text: String,
}

/// Someone who spoke, and the name shown for them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Speaker {
    pub key: String,
    pub name: String,
}

/// Speech by one person, for reading.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paragraph {
    /// When it starts, e.g. "4:05".
    pub time: String,
    /// The speaker's key (see [`speakers`] for their name).
    pub speaker: String,
    pub text: String,
}

/// Identifies a speaker within a meeting. With two channels, everything on the first one is the
/// person recording.
fn speaker_key(segment: &Segment, channels: u8) -> String {
    if channels > 1 && segment.channel == 0 {
        "you".to_string()
    } else {
        format!("{}-{}", segment.channel, segment.speaker)
    }
}

/// The segments to show: all of them, except that with two channels, what the microphone picked up
/// from the Mac's speakers is left out. Without headphones the microphone hears the others too, so
/// their words would otherwise show up twice, once as "You".
fn heard(transcript: &Transcript) -> Vec<&Segment> {
    if transcript.channels < 2 {
        return transcript.segments.iter().collect();
    }
    transcript
        .segments
        .iter()
        .filter(|segment| segment.channel != 0 || !is_echo(segment, &transcript.segments))
        .collect()
}

/// Whether most of a microphone segment's words were heard from the Mac at about the same time.
fn is_echo(mic: &Segment, segments: &[Segment]) -> bool {
    let said = words(&mic.text);
    if said.is_empty() {
        return false;
    }
    let mut from_the_mac: Vec<String> = segments
        .iter()
        .filter(|other| other.channel != 0)
        .filter(|other| {
            other.start <= mic.end + ECHO_SECONDS && mic.start <= other.end + ECHO_SECONDS
        })
        .flat_map(|other| words(&other.text))
        .collect();
    let mut matched = 0;
    for word in &said {
        if let Some(at) = from_the_mac.iter().position(|heard| heard == word) {
            from_the_mac.swap_remove(at);
            matched += 1;
        }
    }
    matched as f64 >= said.len() as f64 * ECHO_WORDS
}

/// Lowercase words without punctuation, for comparing what was said.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// Everyone who spoke, in the order they first spoke, with the names given to them or "You",
/// "Speaker 1", "Speaker 2"…
pub fn speakers(transcript: &Transcript, names: &BTreeMap<String, String>) -> Vec<Speaker> {
    let mut keys: Vec<String> = Vec::new();
    for segment in heard(transcript) {
        let key = speaker_key(segment, transcript.channels);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let mut number = 0;
    keys.into_iter()
        .map(|key| {
            // Numbered even when renamed, so naming one speaker doesn't renumber the others.
            let default = if key == "you" {
                "You".to_string()
            } else {
                number += 1;
                format!("Speaker {number}")
            };
            let name = names.get(&key).cloned().unwrap_or(default);
            Speaker { key, name }
        })
        .collect()
}

/// The transcript in paragraphs: what one person said until someone else spoke (or a minute
/// went by).
pub fn paragraphs(transcript: &Transcript) -> Vec<Paragraph> {
    let mut paragraphs: Vec<(f64, Paragraph)> = Vec::new();
    for segment in heard(transcript) {
        let text = segment.text.trim();
        if text.is_empty() {
            continue;
        }
        let key = speaker_key(segment, transcript.channels);
        match paragraphs.last_mut() {
            Some((start, paragraph))
                if paragraph.speaker == key && segment.start - *start < MAX_PARAGRAPH_SECONDS =>
            {
                paragraph.text.push(' ');
                paragraph.text.push_str(text);
            }
            _ => paragraphs.push((
                segment.start,
                Paragraph {
                    time: timestamp(segment.start),
                    speaker: key,
                    text: text.to_string(),
                },
            )),
        }
    }
    paragraphs
        .into_iter()
        .map(|(_, paragraph)| paragraph)
        .collect()
}

/// The transcript as plain text, for copying: "[4:05] Anna: …", a blank line between paragraphs.
pub fn plain_text(transcript: &Transcript, names: &BTreeMap<String, String>) -> String {
    let speakers = speakers(transcript, names);
    paragraphs(transcript)
        .iter()
        .map(|paragraph| {
            let name = speakers
                .iter()
                .find(|speaker| speaker.key == paragraph.speaker)
                .map_or("?", |speaker| speaker.name.as_str());
            format!("[{}] {name}: {}", paragraph.time, paragraph.text)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Gives a speaker a name, or with an empty name goes back to "Speaker N".
pub fn rename_speaker(
    meeting: &mut Meeting,
    transcript: &Transcript,
    key: &str,
    name: &str,
) -> Result<(), String> {
    if !speakers(transcript, &BTreeMap::new())
        .iter()
        .any(|speaker| speaker.key == key)
    {
        return Err("That speaker isn't in this meeting.".to_string());
    }
    let name = name.trim();
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "Use a shorter name (up to {MAX_NAME_CHARS} characters)."
        ));
    }
    if name.is_empty() {
        meeting.speaker_names.remove(key);
    } else {
        meeting
            .speaker_names
            .insert(key.to_string(), name.to_string());
    }
    Ok(())
}

/// "4:05", or "1:02:03" from an hour on.
pub fn timestamp(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start: f64, channel: u8, speaker: u32, text: &str) -> Segment {
        Segment {
            start,
            end: start + 2.0,
            channel,
            speaker,
            text: text.to_string(),
        }
    }

    fn meeting() -> Meeting {
        Meeting {
            id: 1,
            started_at_ms: 1,
            language: Language::En,
            duration_seconds: 120.0,
            status: Status::Done,
            speaker_names: BTreeMap::new(),
            note: None,
        }
    }

    fn one_microphone() -> Transcript {
        Transcript {
            channels: 1,
            segments: vec![
                segment(1.0, 0, 1, "Shall we start?"),
                segment(3.5, 0, 1, " Good. "),
                segment(5.0, 0, 0, "Yes, let's."),
                segment(9.0, 0, 1, ""),
                segment(65.0, 0, 1, "First item."),
            ],
        }
    }

    #[test]
    fn speakers_are_numbered_in_the_order_they_spoke() {
        let speakers = speakers(&one_microphone(), &BTreeMap::new());
        assert_eq!(
            speakers,
            vec![
                Speaker {
                    key: "0-1".into(),
                    name: "Speaker 1".into()
                },
                Speaker {
                    key: "0-0".into(),
                    name: "Speaker 2".into()
                },
            ]
        );
    }

    #[test]
    fn with_two_channels_the_first_is_you() {
        let transcript = Transcript {
            channels: 2,
            segments: vec![
                segment(0.0, 1, 3, "Hi, can you hear me?"),
                segment(2.0, 0, 0, "Yes."),
                segment(4.0, 1, 0, "Hello from me too."),
            ],
        };
        let names: Vec<String> = speakers(&transcript, &BTreeMap::new())
            .into_iter()
            .map(|speaker| speaker.name)
            .collect();
        assert_eq!(names, ["Speaker 1", "You", "Speaker 2"]);
    }

    #[test]
    fn the_others_heard_through_the_microphone_are_not_shown_twice() {
        let mut echo = segment(0.3, 0, 0, "can you hear me now?");
        echo.end = 2.4;
        let transcript = Transcript {
            channels: 2,
            segments: vec![
                segment(0.0, 1, 0, "Can you hear me now?"),
                echo,
                segment(2.5, 0, 0, "Yes, I can."),
                segment(5.0, 1, 0, "Sounds good."),
                segment(5.2, 0, 0, "I think we should ship on Friday."),
            ],
        };
        let said: Vec<(String, String)> = paragraphs(&transcript)
            .into_iter()
            .map(|p| (p.speaker, p.text))
            .collect();
        assert_eq!(
            said,
            [
                ("1-0".to_string(), "Can you hear me now?".to_string()),
                ("you".to_string(), "Yes, I can.".to_string()),
                ("1-0".to_string(), "Sounds good.".to_string()),
                (
                    "you".to_string(),
                    "I think we should ship on Friday.".to_string()
                ),
            ]
        );
    }

    #[test]
    fn with_one_microphone_nothing_counts_as_an_echo() {
        let transcript = Transcript {
            channels: 1,
            segments: vec![segment(0.0, 0, 0, "Hello."), segment(0.5, 0, 1, "Hello.")],
        };
        assert_eq!(paragraphs(&transcript).len(), 2);
    }

    #[test]
    fn paragraphs_join_what_one_person_said() {
        let paragraphs = paragraphs(&one_microphone());
        let summary: Vec<(&str, &str, &str)> = paragraphs
            .iter()
            .map(|p| (p.time.as_str(), p.speaker.as_str(), p.text.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("0:01", "0-1", "Shall we start? Good."),
                ("0:05", "0-0", "Yes, let's."),
                ("1:05", "0-1", "First item."),
            ]
        );
    }

    #[test]
    fn long_monologues_are_split_every_minute() {
        let transcript = Transcript {
            channels: 1,
            segments: (0..5)
                .map(|i| segment(f64::from(i) * 25.0, 0, 0, "More."))
                .collect(),
        };
        let times: Vec<String> = paragraphs(&transcript)
            .into_iter()
            .map(|p| p.time)
            .collect();
        assert_eq!(times, ["0:00", "1:15"]);
    }

    #[test]
    fn renamed_speakers_show_up_in_the_copied_text() {
        let transcript = one_microphone();
        let mut meeting = meeting();
        rename_speaker(&mut meeting, &transcript, "0-0", "  Anna ").unwrap();
        assert_eq!(
            plain_text(&transcript, &meeting.speaker_names),
            "[0:01] Speaker 1: Shall we start? Good.\n\n\
             [0:05] Anna: Yes, let's.\n\n\
             [1:05] Speaker 1: First item."
        );
        // An empty name goes back to the number.
        rename_speaker(&mut meeting, &transcript, "0-0", " ").unwrap();
        assert!(meeting.speaker_names.is_empty());
    }

    #[test]
    fn renaming_checks_the_speaker_and_the_name() {
        let transcript = one_microphone();
        let mut meeting = meeting();
        assert!(rename_speaker(&mut meeting, &transcript, "0-7", "Anna").is_err());
        assert!(rename_speaker(&mut meeting, &transcript, "0-0", &"a".repeat(61)).is_err());
        assert!(meeting.speaker_names.is_empty());
    }

    #[test]
    fn timestamps_add_hours_only_when_needed() {
        assert_eq!(timestamp(0.4), "0:00");
        assert_eq!(timestamp(245.9), "4:05");
        assert_eq!(timestamp(3723.0), "1:02:03");
    }

    #[test]
    fn work_in_progress_is_stopped_after_a_crash() {
        assert_eq!(Status::Recording.recovered(), Status::Interrupted);
        assert!(Status::Transcribing.recovered().can_transcribe());
        assert_eq!(Status::Done.recovered(), Status::Done);
    }

    #[test]
    fn what_can_be_done_with_a_meeting() {
        let failed = Status::Failed {
            message: "x".into(),
        };
        assert!(failed.can_transcribe() && failed.can_delete());
        assert!(Status::Interrupted.can_transcribe());
        assert!(!Status::Done.can_transcribe() && Status::Done.can_delete());
        for busy in [Status::Recording, Status::Transcribing] {
            assert!(!busy.can_transcribe() && !busy.can_delete());
        }
    }

    #[test]
    fn statuses_are_saved_with_a_state_tag() {
        let json = serde_json::to_value(Status::Failed {
            message: "Offline".into(),
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"state": "failed", "message": "Offline"})
        );
        let older: Meeting = serde_json::from_str(
            r#"{"id": 5, "startedAtMs": 5, "language": "cs", "durationSeconds": 3.0,
                "status": {"state": "done"}}"#,
        )
        .unwrap();
        assert!(older.speaker_names.is_empty());
    }
}

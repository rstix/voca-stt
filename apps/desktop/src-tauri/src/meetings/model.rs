//! Meetings as stored on disk, and the rules for them. Nothing here touches the disk, the
//! microphone or the network, so all of it is covered by unit tests.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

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
/// echo: the speakers' sound reaching the microphone, a fraction of a second later.
const ECHO_SECONDS: f64 = 0.5;
/// Share of a microphone line's words that must also be heard from the Mac for it to count as an
/// echo. High, because hiding something the person said is worse than showing an echo twice.
const ECHO_WORDS: f64 = 0.8;
/// Lines this short ("Yes.", "Okay, thanks.") are also natural replies, so they only count as an
/// echo when the Mac said exactly the same words at the same moment.
const SHORT_LINE_WORDS: usize = 2;
/// How finely the Mac's audio is checked for sound, to tell who is "You" (seconds).
pub const ACTIVITY_SECONDS: f64 = 0.1;
/// A speaker is "You" if the Mac's audio had sound for less than this share of their speech.
/// The others in a call come through the Mac, so it has sound for most of theirs.
const YOU_MAX_MAC_SHARE: f64 = 0.5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Recording,
    /// Recorded and kept on this Mac, waiting for the person to transcribe it (that is when it
    /// costs money) or delete it.
    Recorded,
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
        matches!(
            self,
            Status::Recorded | Status::Failed { .. } | Status::Interrupted
        )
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

/// How long a meeting has been recorded, leaving out pauses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    /// Recorded before the current stretch.
    before: Duration,
    /// When the current stretch started; `None` while paused.
    running_since: Option<Instant>,
}

impl Clock {
    pub fn start(now: Instant) -> Clock {
        Clock {
            before: Duration::ZERO,
            running_since: Some(now),
        }
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.before
            + self
                .running_since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since))
    }

    pub fn paused(&self) -> bool {
        self.running_since.is_none()
    }

    pub fn pause(&mut self, now: Instant) {
        self.before = self.elapsed(now);
        self.running_since = None;
    }

    pub fn resume(&mut self, now: Instant) {
        if self.paused() {
            self.running_since = Some(now);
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
    /// What transcribing it cost in US dollars, as estimated by the server.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// Whether its recording is still on this Mac (worked out when listing; not saved).
    #[serde(default, skip_deserializing)]
    pub has_recording: bool,
}

/// What the server heard: who spoke when. Saved as `transcript.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    /// 1: one channel: the microphone, with the Mac's audio mixed in if it had sound.
    /// 2 (meetings transcribed before Voca mixed them): you (channel 0) and everyone else
    /// (channel 1).
    pub channels: u8,
    /// With the Mac's audio mixed in: the speakers who are the person recording.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub you: Vec<u32>,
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

/// Identifies a speaker within a meeting: "you" for the person recording (see [`you_speakers`];
/// in two-channel meetings with speech from the Mac, everyone on the microphone), otherwise the
/// channel and the speaker's number.
fn speaker_key(segment: &Segment, two_sided: bool, you: &[u32]) -> String {
    if segment.channel == 0 && (two_sided || you.contains(&segment.speaker)) {
        "you".to_string()
    } else {
        format!("{}-{}", segment.channel, segment.speaker)
    }
}

/// What to show: each segment that was really said, with its speaker's key. With the Mac's audio,
/// what the microphone picked up from the Mac's speakers is left out: without headphones the
/// microphone hears the others too, and their words would otherwise show up twice, as "You".
fn lines(transcript: &Transcript) -> Vec<(&Segment, String)> {
    let from_the_mac: Vec<(&Segment, Vec<String>)> = transcript
        .segments
        .iter()
        .filter(|segment| segment.channel != 0)
        .map(|segment| (segment, words(&segment.text)))
        .filter(|(_, said)| !said.is_empty())
        .collect();
    // A channel of the Mac's audio with nobody speaking on it (say, one notification sound in an
    // in-person meeting) doesn't make everyone on the microphone "You".
    let two_sided = transcript.channels > 1 && !from_the_mac.is_empty();
    transcript
        .segments
        .iter()
        .filter(|segment| !two_sided || segment.channel != 0 || !is_echo(segment, &from_the_mac))
        .map(|segment| (segment, speaker_key(segment, two_sided, &transcript.you)))
        .collect()
}

/// Who the person recording is, in a recording with the Mac's audio mixed in: the speakers the
/// Mac was (mostly) quiet for while they spoke. The others in a call came through the Mac.
/// `mac_sound` says, for each [`ACTIVITY_SECONDS`], whether the Mac's audio had sound.
pub fn you_speakers(segments: &[Segment], mac_sound: &[bool]) -> Vec<u32> {
    // For each speaker: how much of their speech was checked, and how much of it the Mac had sound.
    let mut checked: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    for segment in segments.iter().filter(|segment| segment.channel == 0) {
        // The blocks the segment touches (less a hair, so 2.0 / 0.1 doesn't round up to 21).
        let blocks = |seconds: f64| (seconds / ACTIVITY_SECONDS).max(0.0);
        let from = (blocks(segment.start).floor() as usize).min(mac_sound.len());
        let to = ((blocks(segment.end) - 1e-6).ceil() as usize).min(mac_sound.len());
        if from >= to {
            continue;
        }
        let loud = mac_sound[from..to].iter().filter(|&&loud| loud).count();
        let (total, with_sound) = checked.entry(segment.speaker).or_default();
        *total += to - from;
        *with_sound += loud;
    }
    checked
        .into_iter()
        .filter(|&(_, (total, with_sound))| (with_sound as f64) < total as f64 * YOU_MAX_MAC_SHARE)
        .map(|(speaker, _)| speaker)
        .collect()
}

/// Whether a microphone segment is an echo: (nearly) the same words, heard from the Mac at the
/// same moment.
fn is_echo(mic: &Segment, from_the_mac: &[(&Segment, Vec<String>)]) -> bool {
    let said = words(&mic.text);
    if said.is_empty() {
        return false;
    }
    let near: Vec<&(&Segment, Vec<String>)> = from_the_mac
        .iter()
        .filter(|(other, _)| {
            other.start <= mic.end + ECHO_SECONDS && mic.start <= other.end + ECHO_SECONDS
        })
        .collect();
    if said.len() <= SHORT_LINE_WORDS {
        return near.iter().any(|(other, heard)| {
            *heard == said && (other.start - mic.start).abs() <= ECHO_SECONDS
        });
    }
    let mut heard: Vec<&String> = near.iter().flat_map(|(_, heard)| heard).collect();
    let mut matched = 0;
    for word in &said {
        if let Some(at) = heard.iter().position(|other| *other == word) {
            heard.swap_remove(at);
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
    view(transcript, names).0
}

/// The transcript in paragraphs: what one person said until someone else spoke (or a minute
/// went by).
#[cfg(test)]
pub fn paragraphs(transcript: &Transcript) -> Vec<Paragraph> {
    view(transcript, &BTreeMap::new()).1
}

/// The speakers and the paragraphs, worked out together (finding echoes is the slow part).
pub fn view(
    transcript: &Transcript,
    names: &BTreeMap<String, String>,
) -> (Vec<Speaker>, Vec<Paragraph>) {
    let lines = lines(transcript);

    let mut keys: Vec<&str> = Vec::new();
    for (_, key) in &lines {
        if !keys.contains(&key.as_str()) {
            keys.push(key);
        }
    }
    let mut number = 0;
    let speakers = keys
        .into_iter()
        .map(|key| {
            // Numbered even when renamed, so naming one speaker doesn't renumber the others.
            let default = if key == "you" {
                "You".to_string()
            } else {
                number += 1;
                format!("Speaker {number}")
            };
            let name = names.get(key).cloned().unwrap_or(default);
            Speaker {
                key: key.to_string(),
                name,
            }
        })
        .collect();

    let mut paragraphs: Vec<(f64, Paragraph)> = Vec::new();
    for (segment, key) in lines {
        let text = segment.text.trim();
        if text.is_empty() {
            continue;
        }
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
    let paragraphs = paragraphs
        .into_iter()
        .map(|(_, paragraph)| paragraph)
        .collect();
    (speakers, paragraphs)
}

/// A meeting's notes with `note` added, unless it is already there.
pub fn with_note(notes: Option<String>, note: Option<String>) -> Option<String> {
    match (notes, note) {
        (Some(notes), Some(note)) if notes.contains(&note) => Some(notes),
        (Some(notes), Some(note)) => Some(format!("{notes}\n{note}")),
        (notes, note) => notes.or(note),
    }
}

/// The transcript as plain text, for copying: "[4:05] Anna: …", a blank line between paragraphs.
pub fn plain_text(transcript: &Transcript, names: &BTreeMap<String, String>) -> String {
    let (speakers, paragraphs) = view(transcript, names);
    paragraphs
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
            cost_usd: None,
            has_recording: false,
        }
    }

    fn one_microphone() -> Transcript {
        Transcript {
            channels: 1,
            you: Vec::new(),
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
            you: Vec::new(),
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
            you: Vec::new(),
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
    fn short_replies_and_mixed_lines_are_kept() {
        let transcript = Transcript {
            channels: 2,
            you: Vec::new(),
            segments: vec![
                segment(1.0, 1, 0, "Yes, let's ship it on Friday."),
                // A reply, not an echo: the same word, but not the same line.
                segment(2.9, 0, 0, "Yes."),
                segment(10.0, 1, 0, "Okay."),
                // The same short line at the same moment: an echo.
                segment(10.2, 0, 0, "Okay."),
                segment(20.0, 1, 0, "Can you hear me now?"),
                // An echo and an answer run together: kept, so the answer isn't lost.
                segment(20.3, 0, 0, "can you hear me now yes I can"),
            ],
        };
        let mine: Vec<String> = paragraphs(&transcript)
            .into_iter()
            .filter(|p| p.speaker == "you")
            .map(|p| p.text)
            .collect();
        assert_eq!(mine, ["Yes.", "can you hear me now yes I can"]);
    }

    #[test]
    fn without_speech_from_the_mac_the_microphone_speakers_are_numbered() {
        // An in-person meeting with one notification sound: two channels, nobody on the second.
        let transcript = Transcript {
            channels: 2,
            you: Vec::new(),
            segments: vec![segment(0.0, 0, 0, "Morning."), segment(1.0, 0, 1, "Hi!")],
        };
        let names: Vec<String> = speakers(&transcript, &BTreeMap::new())
            .into_iter()
            .map(|speaker| speaker.name)
            .collect();
        assert_eq!(names, ["Speaker 1", "Speaker 2"]);
    }

    #[test]
    fn you_are_who_spoke_while_the_mac_was_quiet() {
        // Ten seconds: the Mac has sound from 2 s to 6 s (someone in the call talking).
        let mac_sound: Vec<bool> = (0..100).map(|block| (20..60).contains(&block)).collect();
        let mut segments = vec![
            segment(0.0, 0, 1, "Ahoj, slyšíme se?"),
            segment(2.0, 0, 0, "Jo, slyšíme."),
            segment(4.0, 0, 0, "Tak začneme."),
            segment(6.0, 0, 1, "Super."),
            // A quick "mhm" while the other person talked doesn't make you someone else.
            segment(3.0, 0, 1, "Mhm."),
        ];
        segments[4].end = 3.5;
        assert_eq!(you_speakers(&segments, &mac_sound), [1]);

        let transcript = Transcript {
            channels: 1,
            you: you_speakers(&segments, &mac_sound),
            segments,
        };
        let names: Vec<String> = speakers(&transcript, &BTreeMap::new())
            .into_iter()
            .map(|speaker| speaker.name)
            .collect();
        assert_eq!(names, ["You", "Speaker 1"]);
    }

    #[test]
    fn without_the_macs_audio_nobody_is_you() {
        let segments = vec![segment(0.0, 0, 0, "Morning."), segment(2.0, 0, 1, "Hi!")];
        assert!(you_speakers(&segments, &[]).is_empty());
        // Speech past the end of the Mac's audio can't be checked either.
        assert!(you_speakers(&[segment(20.0, 0, 0, "Late.")], &[false; 10]).is_empty());
    }

    #[test]
    fn transcripts_from_before_mixing_still_load() {
        let older: Transcript = serde_json::from_str(
            r#"{"channels": 2, "segments": [
                {"start": 0.0, "end": 1.0, "channel": 0, "speaker": 0, "text": "Hi."}]}"#,
        )
        .unwrap();
        assert!(older.you.is_empty());
        assert_eq!(speakers(&older, &BTreeMap::new())[0].name, "Speaker 1");
    }

    #[test]
    fn notes_are_added_once() {
        let started = Some("Only your microphone is being recorded.".to_string());
        assert_eq!(with_note(None, started.clone()), started);
        assert_eq!(with_note(started.clone(), None), started);
        assert_eq!(with_note(started.clone(), started.clone()), started);
        assert_eq!(
            with_note(started, Some("Your Mac's audio was silent.".into())).as_deref(),
            Some("Only your microphone is being recorded.\nYour Mac's audio was silent.")
        );
    }

    #[test]
    fn with_one_microphone_nothing_counts_as_an_echo() {
        let transcript = Transcript {
            channels: 1,
            you: Vec::new(),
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
            you: Vec::new(),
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
    fn the_clock_leaves_out_pauses() {
        let t0 = Instant::now();
        let at = |seconds| t0 + Duration::from_secs(seconds);
        let mut clock = Clock::start(t0);
        assert_eq!(clock.elapsed(at(60)), Duration::from_secs(60));
        clock.pause(at(60));
        assert!(clock.paused());
        // Ten minutes paused: still one minute.
        assert_eq!(clock.elapsed(at(660)), Duration::from_secs(60));
        clock.resume(at(660));
        assert_eq!(clock.elapsed(at(690)), Duration::from_secs(90));
        // Resuming twice doesn't restart the stretch.
        clock.resume(at(700));
        assert_eq!(clock.elapsed(at(700)), Duration::from_secs(100));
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
        // Recorded, waiting for the person: it can be transcribed or thrown away.
        assert!(Status::Recorded.can_transcribe() && Status::Recorded.can_delete());
        assert_eq!(Status::Recorded.recovered(), Status::Recorded);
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
        assert_eq!(older.cost_usd, None);
    }
}

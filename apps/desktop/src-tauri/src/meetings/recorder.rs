//! Records a meeting straight to disk: the microphone, and on macOS also everything the Mac plays
//! (the other people in a call), each as 16 kHz 16-bit mono PCM in its own file. Both are appended
//! every quarter second, so a crash loses at most that much, and nothing builds up in memory
//! however long the meeting is.
//!
//! The microphone comes first and decides when the meeting starts. The Mac's audio starts on a
//! helper thread, because the first time it waits for the person to answer macOS's permission
//! prompt; it joins when it's ready, lined up with the microphone by when each first delivered
//! sound. Afterwards, whichever file falls behind (a source that delivers nothing for a while) is
//! filled with silence. Problems with the Mac's audio never stop the meeting: they become a note.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::AtomicU32,
        mpsc::{self, RecvTimeoutError, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use super::model::timestamp;
use crate::{
    audio::{AudioInput, ErrorHandler},
    wav::{self, Resampler},
};

/// How often the audio so far is written to disk.
const WRITE_EVERY: Duration = Duration::from_millis(250);
/// Audio kept in memory if writing falls behind (a slow disk). Beyond this it is dropped.
const BUFFER_SECONDS: u64 = 30;
/// How long to wait for the microphone to start.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// When one file falls this far behind the other (16 kHz samples: half a second), it is filled
/// with silence, so the two stay in step.
const MAX_LAG: u64 = wav::UPLOAD_RATE as u64 / 2;

/// Called with a note for the meeting, when the Mac's audio couldn't be recorded (or stopped).
pub type NoteHandler = Arc<dyn Fn(String) + Send + Sync>;

pub struct Recorder {
    stop: mpsc::Sender<()>,
    thread: thread::JoinHandle<Result<(), String>>,
}

impl Recorder {
    /// Opens the microphone and starts writing to `mic`. Waits until the microphone is open, so a
    /// missing microphone (or permission) is reported here; later microphone problems go to
    /// `on_error`, and recording stops after a write error. With `computer_audio`, the Mac's audio
    /// is recorded to that file too, as soon as it starts; its problems go to `on_note`.
    pub fn start(
        mic: &Path,
        computer_audio: Option<PathBuf>,
        on_error: ErrorHandler,
        on_note: NoteHandler,
    ) -> Result<Recorder, String> {
        let mic = open_file(mic)?;
        let (stop, stopped) = mpsc::channel();
        let (opened, open_result) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("voca-meeting-audio".into())
            .spawn(move || {
                let notes = Notes(on_note);
                record(mic, computer_audio, stopped, opened, on_error, notes)
            })
            .map_err(|err| format!("Couldn't start recording: {err}"))?;
        match open_result.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(Recorder { stop, thread }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(message)
            }
            Err(_) => {
                let _ = stop.send(());
                Err("The microphone didn't start. Try again.".to_string())
            }
        }
    }

    /// Stops recording and writes the rest of the audio. Returns the problem if saving the
    /// microphone failed.
    pub fn stop(self) -> Result<(), String> {
        let _ = self.stop.send(());
        self.thread
            .join()
            .unwrap_or_else(|_| Err("The recording thread crashed.".to_string()))
    }
}

/// Notes for the meeting about the Mac's audio.
struct Notes(NoteHandler);

impl Notes {
    fn not_started(&self, problem: &str) {
        log::warn!("Recording the meeting without the Mac's audio: {problem}");
        (self.0)(format!("Only your microphone was recorded. {problem}"));
    }

    fn stopped(&self, at: u64, problem: &str) {
        log::warn!("The Mac's audio stopped: {problem}");
        let at = timestamp(at as f64 / f64::from(wav::UPLOAD_RATE));
        (self.0)(format!(
            "Your Mac's audio stopped being recorded at {at}; after that, only your microphone \
             was. {problem} If this keeps happening, restart your Mac."
        ));
    }
}

fn open_file(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| format!("Couldn't save the recording ({err}). Is the disk full?"))
}

fn record(
    mic: File,
    computer_audio: Option<PathBuf>,
    stopped: mpsc::Receiver<()>,
    opened: mpsc::Sender<Result<(), String>>,
    on_error: ErrorHandler,
    notes: Notes,
) -> Result<(), String> {
    let level = Arc::new(AtomicU32::new(0));
    let microphone = match AudioInput::microphone(BUFFER_SECONDS, level, on_error.clone()) {
        Ok(microphone) => microphone,
        Err(message) => {
            let _ = opened.send(Err(message.clone()));
            return Err(message);
        }
    };
    let _ = opened.send(Ok(()));
    let mut mic_writer = PcmWriter::new(mic, microphone.sample_rate);

    let mut starting = computer_audio.map(|path| (start_mac_audio(), path));
    let mut mac: Option<MacAudio> = None;

    // Until stopped (or the Recorder is dropped), write what came in every quarter second.
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(WRITE_EVERY) {
        if let Err(message) = mic_writer.write(&microphone.take()) {
            on_error(message.clone());
            return Err(message);
        }
        // The Mac's audio, once it has started.
        if let Some((pending, path)) = &starting {
            match pending.try_recv() {
                Err(TryRecvError::Empty) => {}
                Ok(Ok((input, problem))) => {
                    match open_file(path) {
                        Ok(file) => mac = Some(MacAudio::new(input, file, problem)),
                        Err(err) => notes.not_started(&err),
                    }
                    starting = None;
                }
                Ok(Err(problem)) => {
                    notes.not_started(&problem);
                    starting = None;
                }
                Err(TryRecvError::Disconnected) => {
                    notes.not_started("Voca couldn't start recording it. Start a new meeting.");
                    starting = None;
                }
            }
        }
        if let Some(recording) = &mut mac
            && let Err(problem) = recording.write(&microphone, &mic_writer)
        {
            notes.stopped(mic_writer.written, &problem);
            if let Some(recording) = mac.take() {
                recording.close();
            }
        }
        // A microphone that delivered nothing for a while (it was switched, say) catches up.
        if let Some(recording) = &mac
            && let Err(message) = mic_writer.catch_up_with(recording.writer.written)
        {
            on_error(message.clone());
            return Err(message);
        }
    }

    if starting.is_some() {
        notes.not_started(
            "It was still starting when the meeting stopped. If macOS asked for permission, allow \
             Voca, then start a new meeting.",
        );
    }
    let rest = microphone.close();
    mic_writer.write(&rest)?;
    if let Some(recording) = mac
        && let Err(problem) = recording.finish()
    {
        notes.stopped(mic_writer.written, &problem);
    }
    mic_writer.finish()
}

/// What starting the Mac's audio gives back: the input, and where its stream reports problems.
type MacStart = Result<(AudioInput, Arc<Mutex<Option<String>>>), String>;

/// Starts the Mac's audio on a helper thread. The first time, macOS shows its permission prompt,
/// and this waits for the answer.
fn start_mac_audio() -> mpsc::Receiver<MacStart> {
    let (sender, receiver) = mpsc::channel();
    let started = thread::Builder::new()
        .name("voca-mac-audio-start".into())
        .spawn(move || {
            let problem = Arc::new(Mutex::new(None));
            let slot = problem.clone();
            // The first problem is kept; the recording thread turns it into a note.
            let on_error: ErrorHandler = Arc::new(move |message| {
                let mut slot = slot.lock().unwrap_or_else(|poison| poison.into_inner());
                slot.get_or_insert(message);
            });
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                AudioInput::computer_audio(BUFFER_SECONDS, on_error)
            }))
            .unwrap_or_else(|_| {
                Err("Something went wrong inside Voca. Start a new meeting.".to_string())
            });
            let _ = sender.send(result.map(|input| (input, problem)));
        });
    if let Err(err) = started {
        log::warn!("Couldn't start the Mac's audio: {err}");
    }
    receiver
}

/// The Mac's audio while it is being recorded.
struct MacAudio {
    input: AudioInput,
    writer: PcmWriter,
    /// The first problem its stream reported.
    problem: Arc<Mutex<Option<String>>>,
    /// Lined up with the microphone yet.
    aligned: bool,
}

impl MacAudio {
    fn new(input: AudioInput, file: File, problem: Arc<Mutex<Option<String>>>) -> MacAudio {
        let writer = PcmWriter::new(file, input.sample_rate);
        MacAudio {
            input,
            writer,
            problem,
            aligned: false,
        }
    }

    /// Writes what came in, lined up with the microphone. An error means it stopped working.
    fn write(&mut self, microphone: &AudioInput, mic_writer: &PcmWriter) -> Result<(), String> {
        if let Some(problem) = self
            .problem
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            return Err(problem);
        }
        if !self.aligned {
            // Until both have delivered sound, what comes in waits in the input's buffer.
            let (Some(mic_first), Some(mac_first)) =
                (microphone.first_audio(), self.input.first_audio())
            else {
                return Ok(());
            };
            let mut audio = self.input.take();
            match alignment(mic_first, mac_first, self.input.sample_rate) {
                Alignment::Pad(samples) => self.writer.write_silence(samples)?,
                Alignment::Drop(samples) => {
                    audio.drain(..samples.min(audio.len()));
                }
            }
            self.aligned = true;
            self.writer.write(&audio)?;
        } else {
            self.writer.write(&self.input.take())?;
        }
        // No app playing anything may mean nothing delivered: fill the gap with silence.
        self.writer.catch_up_with(mic_writer.written)
    }

    /// Writes the rest and closes the file.
    fn finish(mut self) -> Result<(), String> {
        let rest = self.input.close();
        if self.aligned {
            self.writer.write(&rest)?;
        }
        self.writer.finish()
    }

    /// Stops after a problem, keeping what was written.
    fn close(self) {
        let _ = self.input.close();
        let _ = self.writer.finish();
    }
}

/// How to line the Mac's audio up with the microphone, from when each first delivered sound
/// (the microphone's file starts at its first sound).
#[derive(Debug, PartialEq)]
enum Alignment {
    /// The Mac's audio started later: this many 16 kHz samples of silence go first.
    Pad(u64),
    /// It started earlier: this many of its first samples (at its own rate) are dropped.
    Drop(usize),
}

fn alignment(mic_first: Instant, mac_first: Instant, mac_rate: u32) -> Alignment {
    match mac_first.checked_duration_since(mic_first) {
        Some(later) => Alignment::Pad((later.as_secs_f64() * f64::from(wav::UPLOAD_RATE)) as u64),
        None => {
            let earlier = mic_first.duration_since(mac_first);
            Alignment::Drop((earlier.as_secs_f64() * f64::from(mac_rate)) as usize)
        }
    }
}

/// Turns recorded audio into 16 kHz 16-bit PCM and appends it to a file.
struct PcmWriter {
    file: File,
    resampler: Resampler,
    samples: Vec<f32>,
    bytes: Vec<u8>,
    /// 16 kHz samples written so far.
    written: u64,
}

impl PcmWriter {
    fn new(file: File, sample_rate: u32) -> PcmWriter {
        PcmWriter {
            file,
            resampler: Resampler::new(sample_rate, wav::UPLOAD_RATE),
            samples: Vec::new(),
            bytes: Vec::new(),
            written: 0,
        }
    }

    /// Adds silence when this file has fallen more than [`MAX_LAG`] behind `other` (16 kHz
    /// samples written), so the two files stay in step.
    fn catch_up_with(&mut self, other: u64) -> Result<(), String> {
        let behind = other.saturating_sub(self.written);
        if behind <= MAX_LAG {
            return Ok(());
        }
        self.write_silence(behind)
    }

    /// Appends `samples` (16 kHz) of silence.
    fn write_silence(&mut self, samples: u64) -> Result<(), String> {
        self.samples.clear();
        self.samples.resize(samples as usize, 0.0);
        self.append()
    }

    fn write(&mut self, audio: &[f32]) -> Result<(), String> {
        self.samples.clear();
        self.resampler.push(audio, &mut self.samples);
        self.append()
    }

    fn finish(mut self) -> Result<(), String> {
        self.samples.clear();
        self.resampler.finish(&mut self.samples);
        self.append()?;
        self.file
            .sync_all()
            .map_err(|err| format!("Couldn't save the recording: {err}"))
    }

    fn append(&mut self) -> Result<(), String> {
        if self.samples.is_empty() {
            return Ok(());
        }
        self.bytes.clear();
        self.bytes.extend(
            self.samples
                .iter()
                .flat_map(|&sample| wav::to_i16(sample).to_le_bytes()),
        );
        self.file
            .write_all(&self.bytes)
            .map_err(|err| format!("Couldn't save the recording ({err}). Is the disk full?"))?;
        self.written += self.samples.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_16_khz_16_bit_audio() {
        let dir = std::env::temp_dir().join(format!("voca-recorder-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mic.pcm");
        let _ = std::fs::remove_file(&path);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();

        let mut writer = PcmWriter::new(file, 48_000);
        // One second of a constant level, in uneven pieces like a real microphone.
        for piece in [512, 4_800, 12_000, 30_688] {
            writer.write(&vec![0.5; piece]).unwrap();
        }
        writer.finish().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 16_000 * 2);
        let middle = i16::from_le_bytes([bytes[16_000], bytes[16_001]]);
        assert_eq!(middle, 16_384);
    }

    #[test]
    fn the_mac_audio_is_lined_up_with_the_microphone() {
        let mic = Instant::now();
        // Started a quarter second after the microphone: silence first.
        let later = mic + Duration::from_millis(250);
        assert_eq!(alignment(mic, later, 48_000), Alignment::Pad(4_000));
        // A Bluetooth microphone took 1.5 s to deliver sound: the Mac's first 1.5 s go.
        let earlier = mic - Duration::from_millis(1_500);
        assert_eq!(alignment(mic, earlier, 48_000), Alignment::Drop(72_000));
        assert_eq!(alignment(mic, mic, 48_000), Alignment::Pad(0));
    }

    #[test]
    fn a_silent_source_is_kept_in_step_with_the_microphone() {
        let dir = std::env::temp_dir().join(format!("voca-recorder-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system.pcm");
        let _ = std::fs::remove_file(&path);
        let mut writer = PcmWriter::new(open_file(&path).unwrap(), 16_000);

        // A little behind (normal jitter): left alone.
        writer.write(&[0.25; 4_000]).unwrap();
        writer.catch_up_with(4_000 + MAX_LAG).unwrap();
        assert_eq!(writer.written, 4_000);
        // Two seconds behind (nothing delivered): filled with silence up to the microphone.
        writer.catch_up_with(36_000).unwrap();
        assert_eq!(writer.written, 36_000);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 36_000 * 2);
        assert!(bytes[4_000 * 2..].iter().all(|&byte| byte == 0));
    }
}

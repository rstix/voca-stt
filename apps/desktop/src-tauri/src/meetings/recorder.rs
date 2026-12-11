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
//!
//! A pause writes everything so far and turns both devices off (nothing said meanwhile is kept);
//! resuming continues both files from where the longer one ended, so they stay in step.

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
/// If the Mac's audio delivers nothing at all for this long, it is restarted; then after twice
/// as long each time it stays silent, up to [`MAC_STALL_MAX`].
const MAC_STALL: Duration = Duration::from_secs(10);
const MAC_STALL_MAX: Duration = Duration::from_secs(300);

/// Called with a note for the meeting, when the Mac's audio couldn't be recorded (or stopped).
pub type NoteHandler = Arc<dyn Fn(String) + Send + Sync>;

pub struct Recorder {
    commands: mpsc::Sender<Command>,
    thread: thread::JoinHandle<Result<(), String>>,
}

/// What the recording thread is asked to do, with where to send the answer.
enum Command {
    Pause(mpsc::Sender<Result<(), String>>),
    Resume(mpsc::Sender<Result<(), String>>),
    Stop,
}

impl Recorder {
    /// Opens the microphone (`microphone`: a device id, or empty for the default) and starts
    /// writing to `mic`. Waits until the microphone is open, so a
    /// missing microphone (or permission) is reported here; later microphone problems go to
    /// `on_error`, and recording stops after a write error. With `computer_audio`, the Mac's audio
    /// is recorded to that file too, as soon as it starts; its problems go to `on_note`.
    pub fn start(
        microphone: String,
        mic: &Path,
        computer_audio: Option<PathBuf>,
        on_error: ErrorHandler,
        on_note: NoteHandler,
    ) -> Result<Recorder, String> {
        let mic = open_file(mic)?;
        let (commands, received) = mpsc::channel();
        let (opened, open_result) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("voca-meeting-audio".into())
            .spawn(move || {
                let notes = Notes(on_note);
                record(
                    &microphone,
                    mic,
                    computer_audio,
                    received,
                    opened,
                    on_error,
                    notes,
                )
            })
            .map_err(|err| format!("Couldn't start recording: {err}"))?;
        match open_result.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(Recorder { commands, thread }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(message)
            }
            Err(_) => {
                let _ = commands.send(Command::Stop);
                Err("The microphone didn't start. Try again.".to_string())
            }
        }
    }

    /// For pausing and resuming without holding on to the recorder.
    pub fn control(&self) -> Control {
        Control {
            commands: self.commands.clone(),
        }
    }

    /// Stops recording and writes the rest of the audio. Returns the problem if saving the
    /// microphone failed.
    pub fn stop(self) -> Result<(), String> {
        let _ = self.commands.send(Command::Stop);
        self.thread
            .join()
            .unwrap_or_else(|_| Err("The recording thread crashed.".to_string()))
    }
}

/// Pauses and resumes a [`Recorder`].
pub struct Control {
    commands: mpsc::Sender<Command>,
}

impl Control {
    /// Writes what was recorded so far and stops recording until [`Control::resume`]: nothing
    /// said meanwhile is kept, and the microphone is off.
    pub fn pause(&self) -> Result<(), String> {
        self.ask(Command::Pause)
    }

    /// Records again after a pause. Fails if the microphone can't start again.
    pub fn resume(&self) -> Result<(), String> {
        self.ask(Command::Resume)
    }

    fn ask(&self, command: fn(mpsc::Sender<Result<(), String>>) -> Command) -> Result<(), String> {
        const STOPPED: &str = "The meeting isn't being recorded anymore.";
        let (reply, answer) = mpsc::channel();
        self.commands
            .send(command(reply))
            .map_err(|_| STOPPED.to_string())?;
        // Resuming may wait for a Bluetooth microphone to start again.
        answer
            .recv_timeout(OPEN_TIMEOUT)
            .unwrap_or_else(|_| Err(STOPPED.to_string()))
    }
}

/// Notes for the meeting about the Mac's audio.
struct Notes(NoteHandler);

impl Notes {
    fn not_started(&self, problem: &str) {
        log::warn!("Recording the meeting without the Mac's audio: {problem}");
        (self.0)(format!("Only your microphone was recorded. {problem}"));
    }

    fn gap(&self, from: u64, to: u64) {
        let rate = f64::from(wav::UPLOAD_RATE);
        (self.0)(format!(
            "Your Mac's audio (the others in the call) was missing from {} to {}: macOS stopped \
             sending it, and Voca reconnected it. Only your microphone was recorded in between.",
            timestamp(from as f64 / rate),
            timestamp(to as f64 / rate)
        ));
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
    choice: &str,
    mic: File,
    computer_audio: Option<PathBuf>,
    commands: mpsc::Receiver<Command>,
    opened: mpsc::Sender<Result<(), String>>,
    on_error: ErrorHandler,
    notes: Notes,
) -> Result<(), String> {
    let level = Arc::new(AtomicU32::new(0));
    let microphone = match AudioInput::microphone(choice, BUFFER_SECONDS, level, on_error.clone()) {
        Ok(microphone) => microphone,
        Err(message) => {
            let _ = opened.send(Err(message.clone()));
            return Err(message);
        }
    };
    let _ = opened.send(Ok(()));
    let mut session = Session {
        mic_writer: PcmWriter::new(mic, microphone.sample_rate),
        microphone,
        mac_path: computer_audio.clone(),
        starting: computer_audio.map(|path| (start_mac_audio(), path)),
        mac: None,
        notes,
        paused: false,
        stall: Stall::default(),
        gap_from: None,
    };

    // Until stopped (or the Recorder is dropped), write what came in every quarter second.
    loop {
        let result = match commands.recv_timeout(WRITE_EVERY) {
            Err(RecvTimeoutError::Timeout) => session.write(),
            Ok(Command::Pause(reply)) => {
                let result = session.pause();
                let _ = reply.send(result.clone());
                result
            }
            Ok(Command::Resume(reply)) => {
                let result = session.resume();
                let _ = reply.send(result.clone());
                result
            }
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Err(message) = result {
            on_error(message.clone());
            return Err(message);
        }
    }
    session.finish()
}

/// A meeting being recorded: the microphone, and the Mac's audio once it has started.
struct Session {
    microphone: AudioInput,
    mic_writer: PcmWriter,
    /// The Mac's audio while it is starting, and the file it goes to.
    starting: Option<(mpsc::Receiver<MacStart>, PathBuf)>,
    mac: Option<MacAudio>,
    notes: Notes,
    paused: bool,
    /// Where the Mac's audio goes, to start it again after it stalls.
    mac_path: Option<PathBuf>,
    stall: Stall,
    /// Where (microphone samples) the Mac's audio stopped delivering, until it comes back.
    gap_from: Option<u64>,
}

impl Session {
    /// Writes what came in since the last time. An error means the microphone's file can't be
    /// written: recording stops.
    fn write(&mut self) -> Result<(), String> {
        if self.paused {
            // A device that couldn't be paused still delivers: none of it is kept.
            let _ = self.microphone.take();
            if let Some(recording) = &self.mac {
                let _ = recording.input.take();
            }
            self.join_mac_audio();
            return Ok(());
        }
        self.mic_writer.write(&self.microphone.take())?;
        self.join_mac_audio();
        let mut delivered = None;
        if let Some(recording) = &mut self.mac {
            match recording.write(&self.microphone, &self.mic_writer) {
                Ok(got_audio) => delivered = Some(got_audio),
                Err(problem) => {
                    self.notes.stopped(self.mic_writer.written, &problem);
                    if let Some(recording) = self.mac.take() {
                        recording.close();
                    }
                }
            }
        }
        if let Some(got_audio) = delivered {
            self.watch_mac_audio(got_audio);
        }
        // A microphone that delivered nothing for a while (it was switched, say) catches up.
        if let Some(recording) = &self.mac {
            self.mic_writer.catch_up_with(recording.writer.written)?;
        }
        Ok(())
    }

    /// macOS can silently stop sending the Mac's audio (seen after the sound output changed, say
    /// AirPods connecting during a call): nothing arrives and nothing reports an error. Then it is
    /// restarted, and once it is back, the meeting gets a note saying what is missing.
    fn watch_mac_audio(&mut self, got_audio: bool) {
        let at = self.mic_writer.written;
        if got_audio && let Some(from) = self.gap_from.take() {
            log::info!("The Mac's audio is back");
            self.notes.gap(from, at);
        }
        if !self.stall.should_restart(Instant::now(), got_audio) {
            return;
        }
        let Some(path) = self.mac_path.clone() else {
            return;
        };
        log::warn!("The Mac's audio delivered nothing for a while; restarting it");
        self.gap_from.get_or_insert(at);
        if let Some(recording) = self.mac.take() {
            recording.close();
        }
        self.starting = Some((start_mac_audio(), path));
    }

    /// The Mac's audio joins once it has started.
    fn join_mac_audio(&mut self) {
        let Some((pending, path)) = &self.starting else {
            return;
        };
        match pending.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok((input, problem))) => match open_file(path) {
                Ok(file) => {
                    // Started during a pause: it waits too, and is lined up when recording resumes.
                    if self.paused
                        && let Err(err) = input.pause()
                    {
                        log::warn!("{err}");
                    }
                    let mut recording = MacAudio::new(input, file, problem);
                    // Restarted after a stall: it continues the file, lined up by position.
                    if self.gap_from.is_some() {
                        recording.writer.written =
                            std::fs::metadata(path).map_or(0, |metadata| metadata.len() / 2);
                        if let Err(err) = recording.writer.pad_to(self.mic_writer.written) {
                            log::warn!("{err}");
                        }
                        recording.aligned = true;
                    }
                    self.mac = Some(recording);
                }
                Err(err) => self.notes.not_started(&err),
            },
            Ok(Err(problem)) => self.notes.not_started(&problem),
            Err(TryRecvError::Disconnected) => self
                .notes
                .not_started("Voca couldn't start recording it. Start a new meeting."),
        }
        self.starting = None;
    }

    /// Writes everything so far, then turns the devices off.
    fn pause(&mut self) -> Result<(), String> {
        if self.paused {
            return Ok(());
        }
        self.write()?;
        // If a device can't be paused, what it delivers is thrown away instead (see `write`).
        if let Err(err) = self.microphone.pause() {
            log::warn!("{err}");
        }
        if let Some(recording) = &self.mac
            && let Err(err) = recording.input.pause()
        {
            log::warn!("{err}");
        }
        self.paused = true;
        Ok(())
    }

    /// Turns the devices back on, with both files lined up again: each continues from where the
    /// longer one ended.
    fn resume(&mut self) -> Result<(), String> {
        if !self.paused {
            return Ok(());
        }
        let _ = self.microphone.take();
        if let Some(recording) = &mut self.mac {
            let _ = recording.input.take();
            let end = recording.writer.written.max(self.mic_writer.written);
            self.mic_writer.pad_to(end)?;
            let lined_up = recording
                .writer
                .pad_to(end)
                .and_then(|()| recording.input.resume());
            match lined_up {
                // Lined up by position now, not by when each first delivered sound.
                Ok(()) => recording.aligned = true,
                Err(problem) => {
                    self.notes.stopped(self.mic_writer.written, &problem);
                    if let Some(recording) = self.mac.take() {
                        recording.close();
                    }
                }
            }
        }
        self.microphone.resume()?;
        self.paused = false;
        Ok(())
    }

    /// Writes the rest and closes the files. Returns the problem if saving the microphone failed.
    fn finish(mut self) -> Result<(), String> {
        if self.starting.is_some() {
            self.notes.not_started(
                "It was still starting when the meeting stopped. If macOS asked for permission, \
                 allow Voca, then start a new meeting.",
            );
        }
        let rest = self.microphone.close();
        if !self.paused {
            self.mic_writer.write(&rest)?;
        }
        if let Some(recording) = self.mac.take()
            && let Err(problem) = recording.finish(!self.paused)
        {
            self.notes.stopped(self.mic_writer.written, &problem);
        }
        self.mic_writer.finish()
    }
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

    /// Writes what came in, lined up with the microphone. Returns whether anything arrived. An
    /// error means it stopped working.
    fn write(&mut self, microphone: &AudioInput, mic_writer: &PcmWriter) -> Result<bool, String> {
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
                // Not delivered yet (or the microphone hasn't): it counts as arriving.
                return Ok(self.input.first_audio().is_some() || microphone.first_audio().is_none());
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
            self.writer.catch_up_with(mic_writer.written)?;
            return Ok(true);
        }
        let audio = self.input.take();
        self.writer.write(&audio)?;
        // A gap is filled with silence, so the two files stay in step.
        self.writer.catch_up_with(mic_writer.written)?;
        Ok(!audio.is_empty())
    }

    /// Writes the rest (unless `keep_rest` is off: stopped during a pause) and closes the file.
    fn finish(mut self, keep_rest: bool) -> Result<(), String> {
        let rest = self.input.close();
        if self.aligned && keep_rest {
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

/// When to restart the Mac's audio after it stops delivering: after [`MAC_STALL`] of nothing,
/// then waiting twice as long after each restart that didn't help.
#[derive(Debug, Default)]
struct Stall {
    since: Option<Instant>,
    restarts: u32,
}

impl Stall {
    fn should_restart(&mut self, now: Instant, got_audio: bool) -> bool {
        if got_audio {
            *self = Stall::default();
            return false;
        }
        let since = *self.since.get_or_insert(now);
        let wait = (MAC_STALL * 2_u32.saturating_pow(self.restarts)).min(MAC_STALL_MAX);
        if now.duration_since(since) < wait {
            return false;
        }
        self.restarts += 1;
        self.since = Some(now);
        true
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

    /// Adds silence until `end` (16 kHz samples) have been written.
    fn pad_to(&mut self, end: u64) -> Result<(), String> {
        self.write_silence(end.saturating_sub(self.written))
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
    fn stalled_mac_audio_is_restarted_less_and_less_often() {
        let t0 = Instant::now();
        let at = |seconds| t0 + Duration::from_secs(seconds);
        let mut stall = Stall::default();
        assert!(!stall.should_restart(at(0), false));
        assert!(!stall.should_restart(at(9), false));
        assert!(stall.should_restart(at(10), false));
        // Still nothing: the next try waits 20 s, then 40 s.
        assert!(!stall.should_restart(at(29), false));
        assert!(stall.should_restart(at(30), false));
        assert!(stall.should_restart(at(70), false));
        // Audio again: back to the start.
        assert!(!stall.should_restart(at(71), true));
        assert!(!stall.should_restart(at(75), false));
        assert!(stall.should_restart(at(85), false));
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

        // After a pause, both files continue from where the longer one ended.
        writer.pad_to(40_000).unwrap();
        assert_eq!(writer.written, 40_000);
        writer.pad_to(10_000).unwrap();
        assert_eq!(writer.written, 40_000);
    }
}

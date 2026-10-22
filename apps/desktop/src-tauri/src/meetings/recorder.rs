//! Records a meeting straight to disk: the microphone, and on macOS also everything the Mac plays
//! (the other people in a call), each as 16 kHz 16-bit mono PCM in its own file. Both are appended
//! every quarter second, so a crash loses at most that much, and nothing builds up in memory
//! however long the meeting is.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    sync::{
        Arc,
        atomic::AtomicU32,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use crate::{
    audio::{AudioInput, ErrorHandler},
    wav::{self, Resampler},
};

/// How often the audio so far is written to disk.
const WRITE_EVERY: Duration = Duration::from_millis(250);
/// Audio kept in memory if writing falls behind (a slow disk). Beyond this it is dropped.
const BUFFER_SECONDS: u64 = 30;
/// How long to wait for the recording to start.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// If the Mac's audio falls this far behind the microphone (16 kHz samples: half a second), it is
/// filled with silence, so the two files stay in step.
const MAX_LAG: u64 = wav::UPLOAD_RATE as u64 / 2;

pub struct Recorder {
    stop: mpsc::Sender<()>,
    thread: thread::JoinHandle<Result<(), String>>,
}

/// A recording that started. `computer_audio_problem` says why the Mac's audio isn't being
/// recorded, when it was asked for but couldn't start; the microphone is recorded anyway.
pub struct Started {
    pub recorder: Recorder,
    pub computer_audio_problem: Option<String>,
}

impl Recorder {
    /// Opens the microphone (and with `computer_audio`, the Mac's audio) and starts writing to
    /// the files. Waits until recording has started, so a missing microphone (or permission) is
    /// reported here. Later microphone problems go to `on_error`, from the recording thread;
    /// recording stops after a write error. Problems with the Mac's audio are only logged.
    pub fn start(
        mic: &Path,
        computer_audio: Option<&Path>,
        on_error: ErrorHandler,
    ) -> Result<Started, String> {
        let files = Files {
            mic: open_file(mic)?,
            computer_audio: computer_audio.map(open_file).transpose()?,
        };
        let (stop, stopped) = mpsc::channel();
        let (opened, open_result) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("voca-meeting-audio".into())
            .spawn(move || record(files, stopped, opened, on_error))
            .map_err(|err| format!("Couldn't start recording: {err}"))?;
        match open_result.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(computer_audio_problem)) => Ok(Started {
                recorder: Recorder { stop, thread },
                computer_audio_problem,
            }),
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

    /// Stops recording and writes the rest of the audio. Returns the problem if saving failed.
    pub fn stop(self) -> Result<(), String> {
        let _ = self.stop.send(());
        self.thread
            .join()
            .unwrap_or_else(|_| Err("The recording thread crashed.".to_string()))
    }
}

struct Files {
    mic: File,
    computer_audio: Option<File>,
}

fn open_file(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| format!("Couldn't save the recording: {err}"))
}

fn record(
    files: Files,
    stopped: mpsc::Receiver<()>,
    opened: mpsc::Sender<Result<Option<String>, String>>,
    on_error: ErrorHandler,
) -> Result<(), String> {
    // The Mac's audio first: it takes longer to start, and the two should start together.
    let mut computer_audio_problem = None;
    let mut computer_audio = files.computer_audio.and_then(|file| {
        // If it stops working, the meeting goes on: the gap is filled with silence.
        let log_only: ErrorHandler = Arc::new(|message| log::warn!("{message}"));
        match AudioInput::computer_audio(BUFFER_SECONDS, log_only) {
            Ok(input) => Some((PcmWriter::new(file, input.sample_rate), input)),
            Err(message) => {
                log::warn!("Recording the meeting without the Mac's audio: {message}");
                computer_audio_problem = Some(message);
                None
            }
        }
    });
    let level = Arc::new(AtomicU32::new(0));
    let microphone = match AudioInput::microphone(BUFFER_SECONDS, level, on_error.clone()) {
        Ok(microphone) => microphone,
        Err(message) => {
            let _ = opened.send(Err(message.clone()));
            return Err(message);
        }
    };
    let _ = opened.send(Ok(computer_audio_problem));
    let mut mic_writer = PcmWriter::new(files.mic, microphone.sample_rate);

    // Until stopped (or the Recorder is dropped), write what came in every quarter second.
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(WRITE_EVERY) {
        let written = mic_writer.write(&microphone.take()).and_then(|()| {
            let Some((writer, input)) = &mut computer_audio else {
                return Ok(());
            };
            writer.write(&input.take())?;
            writer.keep_up_with(mic_writer.written)
        });
        if let Err(message) = written {
            on_error(message.clone());
            return Err(message);
        }
    }
    let rest = microphone.close();
    mic_writer.write(&rest)?;
    mic_writer.finish()?;
    if let Some((mut writer, input)) = computer_audio {
        let rest = input.close();
        writer.write(&rest)?;
        writer.finish()?;
    }
    Ok(())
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
    /// samples written). The Mac's audio may deliver nothing while no app plays anything.
    fn keep_up_with(&mut self, other: u64) -> Result<(), String> {
        let behind = other.saturating_sub(self.written);
        if behind <= MAX_LAG {
            return Ok(());
        }
        self.samples.clear();
        self.samples.resize(behind as usize, 0.0);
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
    fn a_silent_source_is_kept_in_step_with_the_microphone() {
        let dir = std::env::temp_dir().join(format!("voca-recorder-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system.pcm");
        let _ = std::fs::remove_file(&path);
        let mut writer = PcmWriter::new(open_file(&path).unwrap(), 16_000);

        // A little behind (normal jitter): left alone.
        writer.write(&[0.25; 4_000]).unwrap();
        writer.keep_up_with(4_000 + MAX_LAG).unwrap();
        assert_eq!(writer.written, 4_000);
        // Two seconds behind (nothing delivered): filled with silence up to the microphone.
        writer.keep_up_with(36_000).unwrap();
        assert_eq!(writer.written, 36_000);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 36_000 * 2);
        assert!(bytes[4_000 * 2..].iter().all(|&byte| byte == 0));
    }
}

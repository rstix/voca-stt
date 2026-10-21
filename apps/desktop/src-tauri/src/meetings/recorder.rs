//! Records a meeting's microphone straight to disk: 16 kHz 16-bit mono PCM, appended every
//! quarter second, so a crash loses at most that much. Nothing builds up in memory however long
//! the meeting is.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::AtomicU32,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use crate::{
    audio::{ErrorHandler, Microphone},
    wav::{self, Resampler},
};

/// How often the audio so far is written to disk.
const WRITE_EVERY: Duration = Duration::from_millis(250);
/// Audio kept in memory if writing falls behind (a slow disk). Beyond this it is dropped.
const BUFFER_SECONDS: u64 = 30;
/// How long to wait for the microphone to start.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Recorder {
    stop: mpsc::Sender<()>,
    thread: thread::JoinHandle<Result<(), String>>,
}

impl Recorder {
    /// Opens the microphone and starts writing to `path`. Waits until the microphone is open, so
    /// a missing microphone (or permission) is reported here. Later problems go to `on_error`,
    /// from the recording thread; recording stops after a write error.
    pub fn start(path: PathBuf, on_error: ErrorHandler) -> Result<Recorder, String> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|err| format!("Couldn't save the recording: {err}"))?;
        let (stop, stopped) = mpsc::channel();
        let (opened, open_result) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("voca-meeting-audio".into())
            .spawn(move || record(file, stopped, opened, on_error))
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

    /// Stops recording and writes the rest of the audio. Returns the problem if saving failed.
    pub fn stop(self) -> Result<(), String> {
        let _ = self.stop.send(());
        self.thread
            .join()
            .unwrap_or_else(|_| Err("The recording thread crashed.".to_string()))
    }
}

fn record(
    file: File,
    stopped: mpsc::Receiver<()>,
    opened: mpsc::Sender<Result<(), String>>,
    on_error: ErrorHandler,
) -> Result<(), String> {
    let level = Arc::new(AtomicU32::new(0));
    let microphone = match Microphone::open(BUFFER_SECONDS, level, on_error.clone()) {
        Ok(microphone) => microphone,
        Err(message) => {
            let _ = opened.send(Err(message.clone()));
            return Err(message);
        }
    };
    let _ = opened.send(Ok(()));
    let mut writer = PcmWriter::new(file, microphone.sample_rate);
    // Until stopped (or the Recorder is dropped), write what came in every quarter second.
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(WRITE_EVERY) {
        if let Err(message) = writer.write(&microphone.take()) {
            on_error(message.clone());
            return Err(message);
        }
    }
    let rest = microphone.close();
    writer.write(&rest)?;
    writer.finish()
}

/// Turns microphone audio into 16 kHz 16-bit PCM and appends it to a file.
struct PcmWriter {
    file: File,
    resampler: Resampler,
    samples: Vec<f32>,
    bytes: Vec<u8>,
}

impl PcmWriter {
    fn new(file: File, sample_rate: u32) -> PcmWriter {
        PcmWriter {
            file,
            resampler: Resampler::new(sample_rate, wav::UPLOAD_RATE),
            samples: Vec::new(),
            bytes: Vec::new(),
        }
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
            .map_err(|err| format!("Couldn't save the recording ({err}). Is the disk full?"))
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
}

//! Microphone capture.
//!
//! A [`Recorder`] opens the default input device and collects mono samples in memory until it
//! is stopped. Audio is never written to disk. The stream lives on its own thread because
//! CoreAudio streams can't be moved between threads.

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::state::MAX_RECORDING;

/// A finished recording: mono samples in the range -1.0..=1.0.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioClip {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl AudioClip {
    pub fn duration(&self) -> Duration {
        if self.sample_rate == 0 {
            return Duration::ZERO;
        }
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(self.sample_rate))
    }

    /// Loudest sample in dBFS (0 = full scale). Silence reports -96.
    pub fn peak_dbfs(&self) -> f32 {
        let peak = self.samples.iter().fold(0.0_f32, |max, s| max.max(s.abs()));
        if peak <= 0.0 {
            -96.0
        } else {
            (20.0 * peak.log10()).max(-96.0)
        }
    }
}

/// Called with a user-facing message when the microphone fails to start or stops working.
pub type ErrorHandler = Arc<dyn Fn(String) + Send + Sync>;

pub struct Recorder {
    stop: mpsc::Sender<()>,
    thread: thread::JoinHandle<Result<AudioClip, String>>,
}

impl Recorder {
    /// Starts capturing from the default microphone. Returns immediately; if the device can't be
    /// opened, `on_error` is called from the audio thread. `level` receives the current input
    /// level (RMS as `f32` bits) for the recording indicator. `requested_at` (the shortcut press)
    /// is only used to log how long the microphone took to start.
    pub fn start(level: Arc<AtomicU32>, on_error: ErrorHandler, requested_at: Instant) -> Recorder {
        let (stop, stopped) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("voca-audio".into())
            .spawn(move || {
                let result = capture(stopped, level, on_error.clone(), requested_at);
                if let Err(message) = &result {
                    on_error(message.clone());
                }
                result
            })
            .expect("failed to spawn audio thread");
        Recorder { stop, thread }
    }

    /// Stops capturing and returns everything recorded so far.
    pub fn stop(self) -> Result<AudioClip, String> {
        let _ = self.stop.send(());
        self.thread
            .join()
            .unwrap_or_else(|_| Err("The audio thread crashed".to_string()))
    }
}

fn capture(
    stopped: mpsc::Receiver<()>,
    level: Arc<AtomicU32>,
    on_error: ErrorHandler,
    requested_at: Instant,
) -> Result<AudioClip, String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No microphone found. Connect one or pick an input in System Settings → Sound.")?;
    let supported = device
        .default_input_config()
        .map_err(|err| format!("Couldn't read the microphone's format: {err}"))?;
    let config = supported.config();
    let samples = Arc::new(Mutex::new(Vec::with_capacity(
        config.sample_rate as usize * 30,
    )));
    let first_audio = Arc::new(OnceLock::new());
    let input = Input {
        channels: usize::from(config.channels.max(1)),
        // Recording stops at MAX_RECORDING anyway; this just bounds memory if it doesn't.
        max_samples: config.sample_rate as usize * (MAX_RECORDING.as_secs() as usize + 10),
        samples: samples.clone(),
        level,
        first_audio: first_audio.clone(),
    };

    let stream = match supported.sample_format() {
        SampleFormat::F32 => build_stream::<f32>(&device, config, input, on_error),
        SampleFormat::F64 => build_stream::<f64>(&device, config, input, on_error),
        SampleFormat::I16 => build_stream::<i16>(&device, config, input, on_error),
        SampleFormat::I32 => build_stream::<i32>(&device, config, input, on_error),
        SampleFormat::U16 => build_stream::<u16>(&device, config, input, on_error),
        other => Err(format!("Unsupported microphone sample format: {other}")),
    }?;
    stream
        .play()
        .map_err(|err| format!("Couldn't start the microphone: {err}"))?;
    log::info!(
        "Microphone started ({} Hz, {} ch, {})",
        config.sample_rate,
        config.channels,
        supported.sample_format()
    );

    // Wait until `stop()` is called (or the Recorder is dropped).
    let _ = stopped.recv();
    drop(stream);

    // How long the device took to deliver sound: anything said before then is lost. Bluetooth
    // headsets are usually the slow ones.
    match first_audio.get() {
        Some(at) => log::info!(
            "Microphone delivered audio {} ms after the shortcut",
            at.duration_since(requested_at).as_millis()
        ),
        None => log::warn!("Microphone delivered no audio before the recording stopped"),
    }

    let mut samples = samples.lock().unwrap_or_else(|poison| poison.into_inner());
    let samples = std::mem::take(&mut *samples);
    Ok(AudioClip {
        samples,
        sample_rate: config.sample_rate,
    })
}

/// Shared between the capture thread and the device callback.
struct Input {
    channels: usize,
    max_samples: usize,
    samples: Arc<Mutex<Vec<f32>>>,
    level: Arc<AtomicU32>,
    /// When the first audio arrived from the device.
    first_audio: Arc<OnceLock<Instant>>,
}

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    input: Input,
    on_error: ErrorHandler,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let Input {
        channels,
        max_samples,
        samples,
        level,
        first_audio,
    } = input;
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                first_audio.get_or_init(Instant::now);
                let mut buffer = samples.lock().unwrap_or_else(|poison| poison.into_inner());
                let mut sum_of_squares = 0.0_f32;
                let mut frames = 0_usize;
                // Downmix every frame to mono by averaging its channels.
                for frame in data.chunks(channels) {
                    let sum: f32 = frame.iter().map(|&s| s.to_sample::<f32>()).sum();
                    let mono = sum / frame.len() as f32;
                    if buffer.len() < max_samples {
                        buffer.push(mono);
                    }
                    sum_of_squares += mono * mono;
                    frames += 1;
                }
                if frames > 0 {
                    let rms = (sum_of_squares / frames as f32).sqrt();
                    level.store(rms.to_bits(), Ordering::Relaxed);
                }
            },
            move |err: cpal::Error| match err.kind() {
                // Glitches and automatic re-routing don't stop the recording.
                cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied => {
                    log::warn!("Microphone notice: {err}");
                }
                cpal::ErrorKind::PermissionDenied => on_error(
                    "Microphone access is off. Allow Voca in System Settings → Privacy & Security → Microphone."
                        .to_string(),
                ),
                _ => on_error(format!("The microphone stopped working: {err}")),
            },
            None,
        )
        .map_err(|err| match err.kind() {
            cpal::ErrorKind::PermissionDenied => {
                "Microphone access is off. Allow Voca in System Settings → Privacy & Security → Microphone."
                    .to_string()
            }
            _ => format!("Couldn't open the microphone: {err}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_follows_sample_count() {
        let clip = AudioClip {
            samples: vec![0.0; 24_000],
            sample_rate: 48_000,
        };
        assert_eq!(clip.duration(), Duration::from_millis(500));
    }

    #[test]
    fn peak_is_reported_in_dbfs() {
        let clip = AudioClip {
            samples: vec![0.0, -0.5, 0.25],
            sample_rate: 48_000,
        };
        assert!((clip.peak_dbfs() - -6.02).abs() < 0.01);

        let silent = AudioClip {
            samples: vec![0.0; 100],
            sample_rate: 48_000,
        };
        assert_eq!(silent.peak_dbfs(), -96.0);
    }
}

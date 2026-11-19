//! Microphone capture.
//!
//! A [`Recorder`] opens the default input device and collects mono samples in memory until it
//! is stopped. Dictation audio is never written to disk. The stream lives on its own thread
//! because CoreAudio streams can't be moved between threads. Meeting notes use [`AudioInput`]
//! directly, for the microphone and the Mac's own audio, taking the audio every moment to write it
//! to disk (see `meetings`).

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, RecvTimeoutError},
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
        crate::wav::dbfs(peak)
    }
}

/// Called with a user-facing message when the microphone fails to start or stops working.
pub type ErrorHandler = Arc<dyn Fn(String) + Send + Sync>;

/// How long stopping a recording may take. Normally a few milliseconds; a Bluetooth microphone
/// that is still starting up can take a couple of seconds. Longer means macOS's audio system is
/// stuck (it can be, after the Mac wakes up), and dictation must not wait for it forever: the
/// next shortcut press would do nothing.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

const STUCK: &str = "The microphone stopped responding, so this recording was lost. Try again; \
                     if it keeps happening, quit Voca and open it again.";

pub struct Recorder {
    stop: mpsc::Sender<()>,
    result: mpsc::Receiver<Result<AudioClip, String>>,
}

impl Recorder {
    /// Starts capturing from the default microphone. Returns immediately; if the device can't be
    /// opened, `on_error` is called from the audio thread. `level` receives the current input
    /// level (RMS as `f32` bits) for the recording indicator. `requested_at` (the shortcut press)
    /// is only used to log how long the microphone took to start.
    pub fn start(
        microphone: String,
        level: Arc<AtomicU32>,
        on_error: ErrorHandler,
        requested_at: Instant,
    ) -> Recorder {
        let report = on_error.clone();
        Recorder::run(
            move |stopped| {
                let result = capture(&microphone, stopped, level, on_error.clone(), requested_at);
                if let Err(message) = &result {
                    on_error(message.clone());
                }
                result
            },
            report,
        )
    }

    /// Runs `capture` on its own thread; it records until it receives the stop message.
    fn run(
        capture: impl FnOnce(mpsc::Receiver<()>) -> Result<AudioClip, String> + Send + 'static,
        on_error: ErrorHandler,
    ) -> Recorder {
        let (stop, stopped) = mpsc::channel();
        let (done, result) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("voca-audio".into())
            .spawn(move || {
                let _ = done.send(capture(stopped));
            });
        if let Err(err) = spawned {
            log::error!("Couldn't start the audio thread: {err}");
            on_error("Couldn't start recording. Try again.".to_string());
        }
        Recorder { stop, result }
    }

    /// Stops capturing and returns everything recorded so far.
    pub fn stop(self) -> Result<AudioClip, String> {
        self.stop_within(STOP_TIMEOUT)
    }

    fn stop_within(self, timeout: Duration) -> Result<AudioClip, String> {
        let _ = self.stop.send(());
        match self.result.recv_timeout(timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                // The audio thread is left behind; whatever it reports later is for a session
                // that is over, and is ignored.
                log::error!("The microphone didn't stop within {timeout:?}; giving up on it");
                Err(STUCK.to_string())
            }
            Err(RecvTimeoutError::Disconnected) => Err("The audio thread crashed".to_string()),
        }
    }
}

fn capture(
    choice: &str,
    stopped: mpsc::Receiver<()>,
    level: Arc<AtomicU32>,
    on_error: ErrorHandler,
    requested_at: Instant,
) -> Result<AudioClip, String> {
    // Recording stops at MAX_RECORDING anyway; this just bounds memory if it doesn't.
    let microphone = AudioInput::microphone(choice, MAX_RECORDING.as_secs() + 10, level, on_error)?;

    // Wait until `stop()` is called (or the Recorder is dropped).
    let _ = stopped.recv();

    // How long the device took to deliver sound: anything said before then is lost. Bluetooth
    // headsets are usually the slow ones.
    match microphone.first_audio() {
        Some(at) => log::info!(
            "Microphone delivered audio {} ms after the shortcut",
            at.duration_since(requested_at).as_millis()
        ),
        None => log::warn!("Microphone delivered no audio before the recording stopped"),
    }
    let sample_rate = microphone.sample_rate;
    Ok(AudioClip {
        samples: microphone.close(),
        sample_rate,
    })
}

/// A microphone that can be chosen in Settings.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Microphone {
    /// What to save in the settings (stable across restarts: on macOS the device's UID).
    pub id: String,
    pub name: String,
}

/// The microphones connected now. Voca's own device for meeting notes isn't one.
pub fn microphones() -> Vec<Microphone> {
    let Ok(devices) = cpal::default_host().input_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device.description().ok()?.name().to_string();
            Some(Microphone { id, name })
        })
        .filter(|microphone| !microphone.name.starts_with("Voca "))
        .collect()
}

/// What an [`AudioInput`] records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Microphone,
    /// Everything the Mac plays: the other people in a call (macOS only).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ComputerAudio,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Microphone => "the microphone",
            Source::ComputerAudio => "your Mac's audio",
        }
    }

    fn access_denied(self) -> String {
        match self {
            Source::Microphone => {
                "Microphone access is off. Allow Voca in System Settings → \
                                   Privacy & Security → Microphone."
            }
            Source::ComputerAudio => {
                "Voca isn't allowed to record your Mac's audio. Allow it in \
                                      System Settings → Privacy & Security → Screen & System Audio \
                                      Recording."
            }
        }
        .to_string()
    }

    fn stopped(self, err: &cpal::Error) -> String {
        match self {
            Source::Microphone => format!("The microphone stopped working: {err}"),
            Source::ComputerAudio => format!("The error was: {err}."),
        }
    }
}

/// An open audio input and what it has delivered so far (mono, -1.0..=1.0). It can be handed to
/// another thread (cpal's streams are `Send`), so a slow start can happen in the background.
pub struct AudioInput {
    stream: cpal::Stream,
    pub sample_rate: u32,
    samples: Arc<Mutex<Vec<f32>>>,
    first_audio: Arc<OnceLock<Instant>>,
    /// For the Mac's audio: the tap the stream records from, removed after the stream stops.
    #[cfg(target_os = "macos")]
    computer_audio: Option<crate::macos::system_audio::ComputerAudio>,
}

impl AudioInput {
    /// Opens the microphone `choice` (a device id from [`microphones`]; empty for the Mac's
    /// default input) and starts recording. A chosen microphone that isn't connected falls back
    /// to the default. Audio that isn't taken is kept up to `max_seconds`; anything after that
    /// is dropped. Problems after a successful start go to `on_error`. `level` receives the input
    /// level (RMS as `f32` bits).
    pub fn microphone(
        choice: &str,
        max_seconds: u64,
        level: Arc<AtomicU32>,
        on_error: ErrorHandler,
    ) -> Result<AudioInput, String> {
        let host = cpal::default_host();
        let chosen = (!choice.is_empty())
            .then(|| choice.parse::<cpal::DeviceId>().ok())
            .flatten()
            .and_then(|id| host.device_by_id(&id));
        if !choice.is_empty() && chosen.is_none() {
            log::info!("The chosen microphone isn't connected; recording from the default one");
        }
        let device = chosen.or_else(|| host.default_input_device()).ok_or(
            "No microphone found. Connect one or pick an input in System Settings → Sound.",
        )?;
        AudioInput::open(&device, Source::Microphone, max_seconds, level, on_error)
    }

    /// Starts recording everything the Mac plays, whatever it plays through (macOS 14.2 and
    /// later). Otherwise like [`AudioInput::microphone`].
    pub fn computer_audio(max_seconds: u64, on_error: ErrorHandler) -> Result<AudioInput, String> {
        #[cfg(target_os = "macos")]
        {
            let tap = crate::macos::system_audio::ComputerAudio::create()?;
            let id = cpal::DeviceId::new(cpal::HostId::CoreAudio, &tap.uid);
            let host = cpal::default_host();
            // The new device should be listed right away; give it a moment in case it isn't.
            let device = (0..20)
                .find_map(|attempt| {
                    if attempt > 0 {
                        thread::sleep(Duration::from_millis(25));
                    }
                    host.device_by_id(&id)
                })
                .ok_or(
                    "Couldn't open the recording of your Mac's audio. Start a new meeting; if it \
                     keeps happening, restart your Mac.",
                )?;
            let level = Arc::new(AtomicU32::new(0));
            let mut input =
                AudioInput::open(&device, Source::ComputerAudio, max_seconds, level, on_error)
                    .map_err(|err| {
                        format!(
                            "{err}. Start a new meeting; if it keeps happening, restart your Mac."
                        )
                    })?;
            input.computer_audio = Some(tap);
            Ok(input)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (max_seconds, on_error);
            Err("Recording the computer's audio is only possible on macOS.".to_string())
        }
    }

    fn open(
        device: &cpal::Device,
        source: Source,
        max_seconds: u64,
        level: Arc<AtomicU32>,
        on_error: ErrorHandler,
    ) -> Result<AudioInput, String> {
        let name = source.name();
        let supported = device
            .default_input_config()
            .map_err(|err| format!("Couldn't read the format of {name}: {err}"))?;
        let config = supported.config();
        let samples = Arc::new(Mutex::new(Vec::with_capacity(
            config.sample_rate as usize * 30,
        )));
        let first_audio = Arc::new(OnceLock::new());
        let input = Input {
            source,
            channels: usize::from(config.channels.max(1)),
            max_samples: config.sample_rate as usize * max_seconds as usize,
            samples: samples.clone(),
            level,
            first_audio: first_audio.clone(),
        };

        let stream = match supported.sample_format() {
            SampleFormat::F32 => build_stream::<f32>(device, config, input, on_error),
            SampleFormat::F64 => build_stream::<f64>(device, config, input, on_error),
            SampleFormat::I16 => build_stream::<i16>(device, config, input, on_error),
            SampleFormat::I32 => build_stream::<i32>(device, config, input, on_error),
            SampleFormat::U16 => build_stream::<u16>(device, config, input, on_error),
            other => Err(format!("Unsupported sample format for {name}: {other}")),
        }?;
        stream
            .play()
            .map_err(|err| format!("Couldn't start {name}: {err}"))?;
        log::info!(
            "Recording {name} ({} Hz, {} ch, {})",
            config.sample_rate,
            config.channels,
            supported.sample_format()
        );
        Ok(AudioInput {
            stream,
            sample_rate: config.sample_rate,
            samples,
            first_audio,
            #[cfg(target_os = "macos")]
            computer_audio: None,
        })
    }

    /// Stops the device delivering audio until [`AudioInput::resume`] (for a microphone, macOS's
    /// recording indicator goes off).
    pub fn pause(&self) -> Result<(), String> {
        self.stream
            .pause()
            .map_err(|err| format!("Couldn't pause the recording: {err}"))
    }

    pub fn resume(&self) -> Result<(), String> {
        self.stream
            .play()
            .map_err(|err| format!("Couldn't resume the recording: {err}"))
    }

    /// Takes the audio delivered since the last call.
    pub fn take(&self) -> Vec<f32> {
        let mut samples = self
            .samples
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        std::mem::take(&mut *samples)
    }

    /// When the device first delivered audio.
    pub fn first_audio(&self) -> Option<Instant> {
        self.first_audio.get().copied()
    }

    /// Stops recording and returns the audio not taken yet.
    pub fn close(self) -> Vec<f32> {
        let AudioInput {
            stream,
            samples,
            #[cfg(target_os = "macos")]
            computer_audio,
            ..
        } = self;
        drop(stream);
        // Only now that nothing records from it.
        #[cfg(target_os = "macos")]
        drop(computer_audio);
        let mut samples = samples.lock().unwrap_or_else(|poison| poison.into_inner());
        std::mem::take(&mut *samples)
    }
}

/// Shared between the capture thread and the device callback.
struct Input {
    source: Source,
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
        source,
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
                cpal::ErrorKind::Xrun
                | cpal::ErrorKind::DeviceChanged
                | cpal::ErrorKind::RealtimeDenied => {
                    log::warn!("Notice while recording {}: {err}", source.name());
                }
                cpal::ErrorKind::PermissionDenied => on_error(source.access_denied()),
                _ => on_error(source.stopped(&err)),
            },
            None,
        )
        .map_err(|err| match err.kind() {
            cpal::ErrorKind::PermissionDenied => source.access_denied(),
            _ => format!("Couldn't open {}: {err}", source.name()),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_errors() -> ErrorHandler {
        Arc::new(|_| {})
    }

    #[test]
    fn stopping_returns_the_recording() {
        let recorder = Recorder::run(
            |stopped| {
                let _ = stopped.recv();
                Ok(AudioClip {
                    samples: vec![0.5; 160],
                    sample_rate: 16_000,
                })
            },
            no_errors(),
        );
        assert_eq!(recorder.stop().unwrap().samples.len(), 160);
    }

    #[test]
    fn a_stuck_microphone_does_not_hold_up_dictation() {
        // Like CoreAudio hanging after the Mac wakes up: the stop message is never read.
        let recorder = Recorder::run(
            |_stopped| {
                thread::sleep(Duration::from_secs(30));
                Err("too late".into())
            },
            no_errors(),
        );
        let started = Instant::now();
        let result = recorder.stop_within(Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(result.unwrap_err().contains("stopped responding"));
    }

    #[test]
    fn a_crashed_audio_thread_is_an_error() {
        let recorder = Recorder::run(|_| panic!("boom"), no_errors());
        assert_eq!(recorder.stop().unwrap_err(), "The audio thread crashed");
    }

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

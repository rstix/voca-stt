//! Turns a recording into text.
//!
//! Milestone 1 has no speech recognition yet. It returns a placeholder describing the
//! recording, which is enough to prove the shortcut → microphone → paste loop end to end.
//! Milestone 2 replaces the body of [`transcribe`] with a call to the Voca server.

use crate::{audio::AudioClip, settings::Language};

/// Below this peak level a recording is treated as silence, which usually means the
/// microphone permission is missing (macOS then delivers silence instead of an error).
const SILENCE_DBFS: f32 = -60.0;

pub fn transcribe(clip: &AudioClip, language: Language) -> Result<String, String> {
    Ok(placeholder(clip, language))
}

fn placeholder(clip: &AudioClip, language: Language) -> String {
    let seconds = clip.duration().as_secs_f32();
    let language = language.code().to_uppercase();
    let peak = clip.peak_dbfs();
    if peak < SILENCE_DBFS {
        format!("[Voca test · {language} · {seconds:.1} s · silence, check microphone access]")
    } else {
        format!("[Voca test · {language} · {seconds:.1} s · peak {peak:.0} dBFS]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_the_recording() {
        let clip = AudioClip {
            samples: vec![0.5; 32_000],
            sample_rate: 16_000,
        };
        assert_eq!(
            transcribe(&clip, Language::Cs).unwrap(),
            "[Voca test · CS · 2.0 s · peak -6 dBFS]"
        );
    }

    #[test]
    fn flags_silent_recordings() {
        let clip = AudioClip {
            samples: vec![0.0; 16_000],
            sample_rate: 16_000,
        };
        assert!(transcribe(&clip, Language::En).unwrap().contains("silence"));
    }
}

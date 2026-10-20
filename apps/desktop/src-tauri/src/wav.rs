//! Preparing a recording for upload: downsampling to 16 kHz and encoding it as 16-bit WAV.
//!
//! Speech recognition doesn't need more than 16 kHz, and it makes the upload a third of the
//! size of the microphone's usual 48 kHz (about 32 KB per second of speech).

/// Sample rate sent to the server.
pub const UPLOAD_RATE: u32 = 16_000;

/// Filter length, in zero crossings of the sinc on each side. More is sharper but slower.
const ZERO_CROSSINGS: f64 = 12.0;
/// Rate pairs needing more distinct filter phases than this compute weights per sample.
const MAX_PHASES: usize = 1024;

/// Changes the sample rate with windowed-sinc interpolation. When going down in rate, this also
/// removes frequencies the new rate can't represent; without that they would fold back into the
/// speech band as noise.
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() || from == 0 || to == 0 {
        return samples.to_vec();
    }
    // Output sample n sits at input position n * from / to. With the ratio reduced to
    // `down / up`, the fractional part of that position takes only `up` different values
    // ("phases"), so each phase's filter weights are computed once, not per sample.
    let divisor = gcd(from, to);
    let (up, down) = ((to / divisor) as u64, (from / divisor) as u64);
    let filter = Filter::new(f64::from(from), f64::from(to));
    let phases: Vec<Vec<f32>> = if up as usize <= MAX_PHASES {
        (0..up)
            .map(|phase| filter.weights(phase as f64 / up as f64))
            .collect()
    } else {
        Vec::new()
    };
    let output_len = (samples.len() as f64 * f64::from(to) / f64::from(from)).round() as u64;
    let reach = filter.reach as i64;

    (0..output_len)
        .map(|n| {
            let base = (n * down / up) as i64;
            let phase = (n * down % up) as usize;
            let computed;
            let weights = match phases.get(phase) {
                Some(weights) => weights,
                None => {
                    computed = filter.weights(phase as f64 / up as f64);
                    &computed
                }
            };
            let mut sum = 0.0_f32;
            let mut total = 0.0_f32;
            for (i, &weight) in weights.iter().enumerate() {
                let k = base + i as i64 - (reach - 1);
                if let Some(&sample) = usize::try_from(k).ok().and_then(|k| samples.get(k)) {
                    sum += sample * weight;
                    total += weight;
                }
            }
            // Dividing by the weights used keeps the level exact, including at the edges.
            if total.abs() > 1e-6 { sum / total } else { 0.0 }
        })
        .collect()
}

/// Windowed-sinc low-pass filter for resampling.
struct Filter {
    /// Cutoff relative to the input's Nyquist frequency, just below the output's.
    cutoff: f64,
    /// Filter half-length, in input samples.
    half_width: f64,
    /// Input samples considered on each side of a position.
    reach: usize,
}

impl Filter {
    fn new(from: f64, to: f64) -> Self {
        let cutoff = (to / from).min(1.0) * 0.95;
        let half_width = ZERO_CROSSINGS / cutoff;
        Filter {
            cutoff,
            half_width,
            reach: half_width.ceil() as usize,
        }
    }

    /// Weights for the input samples around a position whose fractional part is `fraction`,
    /// from offset `-(reach - 1)` to `+reach`.
    fn weights(&self, fraction: f64) -> Vec<f32> {
        let reach = self.reach as i64;
        (-(reach - 1)..=reach)
            .map(|offset| {
                let distance = fraction - offset as f64;
                (sinc(self.cutoff * distance) * blackman(distance / self.half_width)) as f32
            })
            .collect()
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

/// Blackman window over -1..=1.
fn blackman(x: f64) -> f64 {
    if x.abs() >= 1.0 {
        return 0.0;
    }
    let angle = std::f64::consts::PI * x;
    0.42 + 0.5 * angle.cos() + 0.08 * (2.0 * angle).cos()
}

/// Encodes mono samples (-1.0..=1.0) as a 16-bit PCM WAV file.
pub fn encode(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f64, rate: u32, seconds: f64) -> Vec<f32> {
        let count = (f64::from(rate) * seconds) as usize;
        (0..count)
            .map(|i| {
                (2.0 * std::f64::consts::PI * frequency * i as f64 / f64::from(rate)).sin() as f32
            })
            .collect()
    }

    /// RMS of the middle half, away from the edges.
    fn middle_rms(samples: &[f32]) -> f32 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        (middle.iter().map(|s| s * s).sum::<f32>() / middle.len() as f32).sqrt()
    }

    #[test]
    fn same_rate_is_unchanged() {
        let input = vec![0.1, -0.2, 0.3];
        assert_eq!(resample(&input, 16_000, 16_000), input);
    }

    #[test]
    fn output_length_follows_the_rate_ratio() {
        assert_eq!(resample(&vec![0.0; 48_000], 48_000, 16_000).len(), 16_000);
        assert_eq!(resample(&vec![0.0; 44_100], 44_100, 16_000).len(), 16_000);
    }

    #[test]
    fn keeps_a_constant_level() {
        let output = resample(&vec![0.5; 4_800], 48_000, 16_000);
        assert!(output.iter().all(|s| (s - 0.5).abs() < 1e-3));
    }

    #[test]
    fn keeps_speech_frequencies() {
        let output = resample(&sine(1_000.0, 48_000, 0.5), 48_000, 16_000);
        assert!((middle_rms(&output) - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02);
    }

    #[test]
    fn removes_frequencies_above_the_new_limit() {
        // 12 kHz can't exist at 16 kHz (limit 8 kHz); unfiltered, it would alias to 4 kHz.
        let output = resample(&sine(12_000.0, 48_000, 0.5), 48_000, 16_000);
        assert!(middle_rms(&output) < 0.01);
    }

    #[test]
    fn handles_rates_that_need_many_phases() {
        // 47 999 Hz has no common factor with 16 kHz worth sharing: the slow path.
        let output = resample(&sine(1_000.0, 47_999, 0.2), 47_999, 16_000);
        assert_eq!(output.len(), 3_200);
        assert!((middle_rms(&output) - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02);
    }

    #[test]
    fn five_minutes_resample_quickly() {
        let five_minutes = vec![0.1_f32; 48_000 * 300];
        let started = std::time::Instant::now();
        let output = resample(&five_minutes, 48_000, 16_000);
        assert_eq!(output.len(), 16_000 * 300);
        // Generous, as tests may run unoptimized; release builds take a fraction of this.
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
    }

    #[test]
    fn encodes_a_16_bit_mono_wav() {
        let wav = encode(&[0.0, 1.0, -1.0, 0.5], 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1); // channels
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16); // bits
        assert_eq!(&wav[36..40], b"data");
        let samples: Vec<i16> = wav[44..]
            .chunks(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples, vec![0, 32_767, -32_767, 16_384]);
    }
}

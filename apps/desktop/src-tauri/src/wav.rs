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
    let mut resampler = Resampler::new(from, to);
    let mut output = Vec::new();
    resampler.push(samples, &mut output);
    resampler.finish(&mut output);
    output
}

/// [`resample`] for audio that arrives in pieces, like a meeting recorded straight to disk.
/// Feeding it a recording piece by piece gives exactly the same samples as resampling it whole.
pub struct Resampler {
    from: u32,
    to: u32,
    /// Same rate: the audio passes through unchanged.
    passthrough: bool,
    /// Output sample n sits at input position n * down / up (the rate ratio, reduced). The
    /// fractional part of that position takes only `up` different values ("phases"), so each
    /// phase's filter weights are computed once, not per sample.
    up: u64,
    down: u64,
    filter: Filter,
    phases: Vec<Vec<f32>>,
    /// Input that later output samples still need. `pending[0]` is input sample `offset`.
    pending: Vec<f32>,
    offset: u64,
    /// Input samples received so far.
    received: u64,
    /// The next output sample to compute.
    next: u64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let passthrough = from == to || from == 0 || to == 0;
        let divisor = gcd(from, to).max(1);
        let (up, down) = (u64::from(to / divisor), u64::from(from / divisor));
        let filter = Filter::new(f64::from(from), f64::from(to));
        let phases = if !passthrough && up as usize <= MAX_PHASES {
            (0..up)
                .map(|phase| filter.weights(phase as f64 / up as f64))
                .collect()
        } else {
            Vec::new()
        };
        Resampler {
            from,
            to,
            passthrough,
            up: up.max(1),
            down,
            filter,
            phases,
            pending: Vec::new(),
            offset: 0,
            received: 0,
            next: 0,
        }
    }

    /// Adds input and appends every output sample that can be computed so far.
    pub fn push(&mut self, samples: &[f32], output: &mut Vec<f32>) {
        if self.passthrough {
            output.extend_from_slice(samples);
            return;
        }
        self.pending.extend_from_slice(samples);
        self.received += samples.len() as u64;
        // An output sample is ready once all the input around it has arrived.
        let reach = self.filter.reach as u64;
        while self.position(self.next) + reach < self.received {
            output.push(self.compute(self.next));
            self.next += 1;
        }
        self.drop_used_input();
    }

    /// Appends the last output samples, at the end of the input.
    pub fn finish(&mut self, output: &mut Vec<f32>) {
        if self.passthrough {
            return;
        }
        let total = (self.received as f64 * f64::from(self.to) / f64::from(self.from)).round();
        while self.next < total as u64 {
            output.push(self.compute(self.next));
            self.next += 1;
        }
        self.pending.clear();
        self.offset = self.received;
    }

    /// Where output sample `n` sits in the input (rounded down).
    fn position(&self, n: u64) -> u64 {
        n * self.down / self.up
    }

    fn compute(&self, n: u64) -> f32 {
        let base = self.position(n) as i64;
        let phase = (n * self.down % self.up) as usize;
        let computed;
        let weights = match self.phases.get(phase) {
            Some(weights) => weights,
            None => {
                computed = self.filter.weights(phase as f64 / self.up as f64);
                &computed
            }
        };
        let reach = self.filter.reach as i64;
        let mut sum = 0.0_f32;
        let mut total = 0.0_f32;
        for (i, &weight) in weights.iter().enumerate() {
            let k = base + i as i64 - (reach - 1);
            // Before the start or past the end of the input: left out.
            if k < 0 || k as u64 >= self.received {
                continue;
            }
            let sample = self.pending[(k as u64 - self.offset) as usize];
            sum += sample * weight;
            total += weight;
        }
        // Dividing by the weights used keeps the level exact, including at the edges.
        if total.abs() > 1e-6 { sum / total } else { 0.0 }
    }

    /// Forgets input that no later output sample needs, so memory stays small.
    fn drop_used_input(&mut self) {
        let reach = self.filter.reach as u64;
        let first_needed = self.position(self.next).saturating_sub(reach - 1);
        let used = (first_needed.saturating_sub(self.offset) as usize).min(self.pending.len());
        self.pending.drain(..used);
        self.offset += used as u64;
    }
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
        out.extend_from_slice(&to_i16(sample).to_le_bytes());
    }
    out
}

/// A level (0.0..=1.0 of full scale) in dBFS: 0 is full scale, and silence reports -96.
pub fn dbfs(level: f32) -> f32 {
    if level <= 0.0 {
        -96.0
    } else {
        (20.0 * level.log10()).max(-96.0)
    }
}

/// A sample (-1.0..=1.0) as a 16-bit value.
pub fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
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
    fn resampling_in_pieces_gives_the_same_samples() {
        let input: Vec<f32> = sine(440.0, 48_000, 0.4)
            .iter()
            .zip(sine(3_100.0, 48_000, 0.4))
            .map(|(a, b)| a * 0.6 + b * 0.3)
            .collect();
        for (from, piece) in [(48_000, 479), (44_100, 1_024), (47_999, 333), (16_000, 100)] {
            let whole = resample(&input, from, 16_000);
            let mut resampler = Resampler::new(from, 16_000);
            let mut pieces = Vec::new();
            for chunk in input.chunks(piece) {
                resampler.push(chunk, &mut pieces);
            }
            resampler.finish(&mut pieces);
            assert_eq!(pieces, whole, "{from} Hz");
        }
    }

    #[test]
    fn resampling_in_pieces_keeps_little_in_memory() {
        let mut resampler = Resampler::new(48_000, 16_000);
        let mut output = Vec::new();
        for _ in 0..100 {
            resampler.push(&[0.1; 4_800], &mut output);
        }
        assert!(resampler.pending.len() < 100, "{}", resampler.pending.len());
        assert!(output.len() > 159_000);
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

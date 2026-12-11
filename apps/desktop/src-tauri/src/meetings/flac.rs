//! Packs a meeting recording for upload as FLAC: lossless, and about half the size of the raw
//! audio. The recording is read from disk and encoded a block at a time, so even a four-hour
//! meeting never has to fit in memory.
//!
//! The Mac's audio is mixed into the microphone's, so the speech service hears each thing said
//! once. (Sent as two channels, the others were transcribed twice without headphones: once from
//! the Mac, and once from the microphone hearing the Mac's speakers.) Who is "You" is worked out
//! afterwards from when the Mac's audio had sound (see `model::you_speakers`).

use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

use flacenc::{
    bitsink::MemSink,
    component::{BitRepr, Stream, StreamInfo},
    error::Verify,
    source::{Context, Fill, FrameBuf},
};

use super::model::ACTIVITY_SECONDS;
use crate::wav;

/// Samples per channel in each FLAC frame (flacenc's default).
const BLOCK_SIZE: usize = 4096;

#[derive(Debug, PartialEq)]
pub struct Encoded {
    pub seconds: f64,
    /// The microphone's loudest sample in dBFS (0 = full scale). Silence reports -96.
    pub peak_dbfs: f32,
    /// For each tenth of a second ([`ACTIVITY_SECONDS`]), whether the Mac's audio had sound.
    /// Empty without the Mac's audio.
    pub mac_sound: Vec<bool>,
}

/// Encodes the microphone's recording `mic` (16 kHz 16-bit PCM) into the FLAC file `output`, as
/// one channel, with the Mac's audio `mac` mixed in if given. The shorter one is padded with
/// silence.
pub fn encode(mic: &Path, mac: Option<&Path>, output: &Path) -> Result<Encoded, String> {
    encode_files(mic, mac, output).map_err(|err| format!("Couldn't prepare the recording: {err}"))
}

fn encode_files(mic: &Path, mac: Option<&Path>, output: &Path) -> io::Result<Encoded> {
    let channels = 1;
    let open = |path: &Path| -> io::Result<(BufReader<File>, usize)> {
        let file = File::open(path)?;
        let samples = file.metadata()?.len() as usize / 2;
        Ok((BufReader::new(file), samples))
    };
    let (mut mic_reader, mut total) = open(mic)?;
    let mut mac_reader = match mac {
        Some(path) => {
            let (reader, samples) = open(path)?;
            total = total.max(samples);
            Some(reader)
        }
        None => None,
    };
    if total == 0 {
        return Err(io::Error::other("the recording is empty"));
    }

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, err)| invalid(err))?;
    let mut info = StreamInfo::new(wav::UPLOAD_RATE as usize, channels, 16).map_err(invalid)?;
    let mut writer = BufWriter::new(File::create(output)?);
    // A placeholder: the header is written again at the end, when the sizes are known.
    writer.write_all(&header(&info)?)?;

    let mut frame = FrameBuf::with_size(channels, BLOCK_SIZE).map_err(invalid)?;
    let mut context = Context::new(16, channels);
    let mut mic_block = vec![0_u8; BLOCK_SIZE * 2];
    let mut mac_block = vec![0_u8; BLOCK_SIZE * 2];
    let mut mixed = vec![0_u8; BLOCK_SIZE * 2];
    let mut peak = 0_u16;
    let mut mac_sound = SoundMeter::default();
    let mut done = 0;
    while done < total {
        let count = BLOCK_SIZE.min(total - done);
        read_or_silence(&mut mic_reader, &mut mic_block[..count * 2])?;
        if let Some(reader) = &mut mac_reader {
            read_or_silence(reader, &mut mac_block[..count * 2])?;
        }
        let mic_samples = mic_block[..count * 2].as_chunks::<2>().0;
        let mac_samples = mac_block[..count * 2].as_chunks::<2>().0;
        for (i, (mic_sample, mac_sample)) in mic_samples.iter().zip(mac_samples).enumerate() {
            let mut sample = i16::from_le_bytes(*mic_sample);
            peak = peak.max(sample.unsigned_abs());
            if mac_reader.is_some() {
                let mac_sample = i16::from_le_bytes(*mac_sample);
                mac_sound.add(mac_sample);
                sample = sample.saturating_add(mac_sample);
            }
            mixed[i * 2..i * 2 + 2].copy_from_slice(&sample.to_le_bytes());
        }
        (&mut frame, &mut context)
            .fill_le_bytes(&mixed[..count * 2], 2)
            .map_err(invalid)?;
        let number = context.current_frame_number().unwrap_or_default();
        let encoded =
            flacenc::encode_fixed_size_frame(&config, &frame, number, &info).map_err(invalid)?;
        info.update_frame_info(&encoded);
        let mut sink = MemSink::<u8>::new();
        encoded.write(&mut sink).map_err(io::Error::other)?;
        writer.write_all(sink.as_slice())?;
        done += count;
    }

    // Like the reference encoder: one block size for the whole stream (the last block may be
    // shorter), the exact length, and a checksum of the audio.
    info.set_block_sizes(BLOCK_SIZE, BLOCK_SIZE)
        .map_err(invalid)?;
    info.set_total_samples(total);
    info.set_md5_digest(&context.md5_digest());
    let mut file = writer.into_inner().map_err(|err| err.into_error())?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header(&info)?)?;
    file.flush()?;

    Ok(Encoded {
        seconds: total as f64 / f64::from(wav::UPLOAD_RATE),
        peak_dbfs: wav::dbfs(f32::from(peak) / f32::from(i16::MAX)),
        mac_sound: mac_sound.finish(),
    })
}

/// Writes the microphone's recording, with the Mac's audio mixed in if given, as a 16 kHz mono
/// WAV file (for listening; the upload is FLAC). Read and written a block at a time.
pub fn write_wav(mic: &Path, mac: Option<&Path>, output: &Path) -> Result<(), String> {
    write_wav_files(mic, mac, output).map_err(|err| format!("Couldn't save the recording: {err}"))
}

fn write_wav_files(mic: &Path, mac: Option<&Path>, output: &Path) -> io::Result<()> {
    let mut mic_reader = BufReader::new(File::open(mic)?);
    let mut total = mic_reader.get_ref().metadata()?.len() as usize / 2;
    let mut mac_reader = match mac {
        Some(path) => {
            let file = File::open(path)?;
            total = total.max(file.metadata()?.len() as usize / 2);
            Some(BufReader::new(file))
        }
        None => None,
    };
    let mut writer = BufWriter::new(File::create(output)?);
    let data_bytes = (total * 2) as u32;
    let rate = wav::UPLOAD_RATE;
    writer.write_all(b"RIFF")?;
    writer.write_all(&(36 + data_bytes).to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16_u32.to_le_bytes())?;
    writer.write_all(&1_u16.to_le_bytes())?; // PCM
    writer.write_all(&1_u16.to_le_bytes())?; // mono
    writer.write_all(&rate.to_le_bytes())?;
    writer.write_all(&(rate * 2).to_le_bytes())?;
    writer.write_all(&2_u16.to_le_bytes())?;
    writer.write_all(&16_u16.to_le_bytes())?;
    writer.write_all(b"data")?;
    writer.write_all(&data_bytes.to_le_bytes())?;

    let mut mic_block = vec![0_u8; BLOCK_SIZE * 2];
    let mut mac_block = vec![0_u8; BLOCK_SIZE * 2];
    let mut done = 0;
    while done < total {
        let count = BLOCK_SIZE.min(total - done);
        read_or_silence(&mut mic_reader, &mut mic_block[..count * 2])?;
        if let Some(reader) = &mut mac_reader {
            read_or_silence(reader, &mut mac_block[..count * 2])?;
        }
        let mics = mic_block[..count * 2].as_chunks::<2>().0;
        let macs = mac_block[..count * 2].as_chunks::<2>().0;
        for (a, b) in mics.iter().zip(macs) {
            let mut sample = i16::from_le_bytes(*a);
            if mac_reader.is_some() {
                sample = sample.saturating_add(i16::from_le_bytes(*b));
            }
            writer.write_all(&sample.to_le_bytes())?;
        }
        done += count;
    }
    writer.flush()
}

/// Louder than this counts as sound: quiet speech is well above it.
const SOUND_DBFS: f32 = -45.0;

/// [`SOUND_DBFS`] as a 16-bit sample value.
fn sound_threshold() -> u16 {
    (10_f32.powf(SOUND_DBFS / 20.0) * f32::from(i16::MAX)) as u16
}

/// Notes, for each tenth of a second, whether any sample was louder than [`SOUND_DBFS`].
#[derive(Default)]
struct SoundMeter {
    loud: bool,
    count: usize,
    blocks: Vec<bool>,
}

impl SoundMeter {
    const SAMPLES: usize = (ACTIVITY_SECONDS * wav::UPLOAD_RATE as f64) as usize;

    fn add(&mut self, sample: i16) {
        self.loud |= sample.unsigned_abs() >= sound_threshold();
        self.count += 1;
        if self.count == Self::SAMPLES {
            self.blocks.push(self.loud);
            self.loud = false;
            self.count = 0;
        }
    }

    fn finish(mut self) -> Vec<bool> {
        if self.count > 0 {
            self.blocks.push(self.loud);
        }
        self.blocks
    }
}

/// Whether a 16-bit PCM file has at least `seconds` of sound in it (samples louder than
/// [`SOUND_DBFS`], at 16 kHz). Stops reading as soon as it has found that much.
pub fn has_sound(path: &Path, seconds: f64) -> Result<bool, String> {
    let threshold = sound_threshold();
    let needed = (seconds * f64::from(wav::UPLOAD_RATE)) as u64;
    let read = || -> io::Result<bool> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut block = vec![0_u8; 64 * 1024];
        let mut loud = 0_u64;
        loop {
            let count = fill(&mut reader, &mut block)?;
            // Whole samples only: an odd byte can only be the very end of the file.
            for sample in block[..count].as_chunks::<2>().0 {
                if i16::from_le_bytes(*sample).unsigned_abs() >= threshold {
                    loud += 1;
                    if loud >= needed {
                        return Ok(true);
                    }
                }
            }
            if count < block.len() {
                return Ok(false);
            }
        }
    };
    read().map_err(|err| format!("Couldn't read the recording of your Mac's audio: {err}"))
}

/// "fLaC" and the STREAMINFO block: the start of the file, before the first frame.
fn header(info: &StreamInfo) -> io::Result<Vec<u8>> {
    let mut sink = MemSink::<u8>::new();
    Stream::with_stream_info(info.clone())
        .write(&mut sink)
        .map_err(io::Error::other)?;
    Ok(sink.into_inner())
}

/// Fills `bytes` from `reader`, with silence once the reader runs out.
fn read_or_silence(reader: &mut impl Read, bytes: &mut [u8]) -> io::Result<()> {
    let filled = fill(reader, bytes)?;
    bytes[filled..].fill(0);
    Ok(())
}

/// Reads until `bytes` is full or the reader runs out (a single `read` may return less, even an
/// odd number of bytes in the middle of a sample). Returns how many bytes were read.
fn fill(reader: &mut impl Read, bytes: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < bytes.len() {
        match reader.read(&mut bytes[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

fn invalid(err: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("voca-flac-test-{}", std::process::id()))
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_pcm(path: &Path, samples: impl Iterator<Item = i16>) {
        let bytes: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
        fs::write(path, bytes).unwrap();
    }

    fn tone(count: usize, amplitude: f64) -> impl Iterator<Item = i16> {
        (0..count).map(move |i| ((i as f64 * 0.05).sin() * amplitude) as i16)
    }

    /// The STREAMINFO fields the server reads (see services/api/app/audio.py).
    fn stream_info(flac: &[u8]) -> (u64, u64, u64) {
        assert_eq!(&flac[..4], b"fLaC");
        assert_eq!(flac[4], 0x80, "STREAMINFO, the last metadata block");
        let bits = u64::from_be_bytes(flac[18..26].try_into().unwrap());
        (bits >> 44, ((bits >> 41) & 0x7) + 1, bits & 0xF_FFFF_FFFF)
    }

    #[test]
    fn encodes_a_mono_recording() {
        let dir = temp_dir("mono");
        let mic = dir.join("mic.pcm");
        // Not a whole number of blocks, so the last frame is shorter.
        write_pcm(&mic, tone(16_000 * 3 + 123, 8_000.0));
        let output = dir.join("upload.flac");

        let encoded = encode(&mic, None, &output).unwrap();
        assert!((encoded.seconds - 3.0077).abs() < 0.001);
        assert!(encoded.mac_sound.is_empty());
        assert!(
            (encoded.peak_dbfs - -12.27).abs() < 0.05,
            "{}",
            encoded.peak_dbfs
        );
        let flac = fs::read(&output).unwrap();
        assert_eq!(stream_info(&flac), (16_000, 1, 16_000 * 3 + 123));
        // Lossless, but smaller than the raw audio.
        assert!(flac.len() < fs::metadata(&mic).unwrap().len() as usize / 2);
    }

    #[test]
    fn mixes_the_macs_audio_into_one_channel() {
        let dir = temp_dir("mixed");
        let (mic, system) = (dir.join("mic.pcm"), dir.join("system.pcm"));
        // One second of you, then the Mac: half a second quiet, a second of someone talking,
        // and a second of silence. The longer of the two sets the length.
        write_pcm(&mic, tone(16_000, 3_000.0));
        write_pcm(
            &system,
            std::iter::repeat_n(0, 8_000)
                .chain(tone(16_000, 3_000.0))
                .chain(std::iter::repeat_n(0, 16_000)),
        );
        let output = dir.join("upload.flac");

        let encoded = encode(&mic, Some(&system), &output).unwrap();
        assert_eq!(encoded.seconds, 2.5);
        assert_eq!(
            stream_info(&fs::read(&output).unwrap()),
            (16_000, 1, 40_000)
        );
        let expected: Vec<bool> = [(5, false), (10, true), (10, false)]
            .into_iter()
            .flat_map(|(count, loud)| std::iter::repeat_n(loud, count))
            .collect();
        assert_eq!(encoded.mac_sound, expected);
    }

    #[test]
    fn finds_sustained_sound_in_a_file() {
        let dir = temp_dir("sound");
        let path = dir.join("system.pcm");
        // Four seconds of someone talking (a tone at -12 dBFS).
        write_pcm(&path, tone(16_000 * 4, 8_000.0));
        assert!(has_sound(&path, 3.0).unwrap());
        // A notification chime: half a second of sound in ten seconds of silence.
        write_pcm(
            &path,
            std::iter::repeat_n(0, 16_000 * 5)
                .chain(tone(8_000, 8_000.0))
                .chain(std::iter::repeat_n(0, 16_000 * 5)),
        );
        assert!(!has_sound(&path, 3.0).unwrap());
        // Silence, and an empty file.
        write_pcm(&path, std::iter::repeat_n(0, 16_000 * 4));
        assert!(!has_sound(&path, 3.0).unwrap());
        fs::write(&path, b"").unwrap();
        assert!(!has_sound(&path, 3.0).unwrap());
        assert!(has_sound(&dir.join("missing.pcm"), 3.0).is_err());
    }

    #[test]
    fn saves_the_mix_as_a_wav_file() {
        let dir = temp_dir("wav");
        let (mic, system) = (dir.join("mic.pcm"), dir.join("system.pcm"));
        write_pcm(&mic, [1000_i16, 2000, 30000].into_iter());
        write_pcm(&system, [10_i16, 20, 30000, 7].into_iter());
        let output = dir.join("meeting.wav");
        write_wav(&mic, Some(&system), &output).unwrap();
        let bytes = fs::read(&output).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            16_000
        );
        let samples: Vec<i16> = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes(*s))
            .collect();
        // Mixed, clipped instead of wrapping, and as long as the longer file.
        assert_eq!(samples, [1010, 2020, i16::MAX, 7]);
    }

    #[test]
    fn reads_whole_samples_even_from_short_reads() {
        // A reader that hands out one byte at a time, so samples arrive split in two.
        struct Trickle<'a>(&'a [u8]);
        impl Read for Trickle<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let Some((&first, rest)) = self.0.split_first() else {
                    return Ok(0);
                };
                buf[0] = first;
                self.0 = rest;
                Ok(1)
            }
        }
        let bytes: Vec<u8> = [1_i16, -2, 3]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let mut block = [0_u8; 6];
        assert_eq!(fill(&mut Trickle(&bytes), &mut block).unwrap(), 6);
        assert_eq!(block.as_slice(), bytes.as_slice());
    }

    #[test]
    fn reports_silence_and_empty_recordings() {
        let dir = temp_dir("silence");
        let mic = dir.join("mic.pcm");
        write_pcm(&mic, std::iter::repeat_n(0, 5_000));
        let encoded = encode(&mic, None, &dir.join("upload.flac")).unwrap();
        assert_eq!(encoded.peak_dbfs, -96.0);
        // A silent microphone is still silent with the Mac's audio mixed in.
        let system = dir.join("system.pcm");
        write_pcm(&system, tone(5_000, 8_000.0));
        let encoded = encode(&mic, Some(&system), &dir.join("upload.flac")).unwrap();
        assert_eq!(encoded.peak_dbfs, -96.0);

        fs::write(&mic, b"").unwrap();
        assert!(encode(&mic, None, &dir.join("upload.flac")).is_err());
    }
}

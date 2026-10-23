"""Checks uploaded recordings before they are sent to a speech provider."""

import io
import wave
from dataclasses import dataclass

from .errors import ApiError

# The desktop app caps recordings at 5 minutes; allow a little slack.
MAX_SECONDS = 5 * 60 + 10
# Meeting notes: up to 4 hours.
MAX_MEETING_SECONDS = 4 * 3600 + 60
# Size of a plain PCM WAV header, as the desktop app writes it.
_WAV_HEADER_BYTES = 44


def wav_duration(data: bytes) -> float:
    """Returns the length of a PCM WAV recording in seconds, or raises ApiError.

    Usage is billed on this, so it doesn't trust the header alone: a header claiming 1 second in
    front of 5 minutes of audio still counts as 5 minutes (the whole upload goes to the provider).
    """
    seconds = _wav_info(data).seconds
    if seconds > MAX_SECONDS:
        raise ApiError(413, "too_long", "Recordings can be at most 5 minutes long.")
    return seconds


@dataclass(frozen=True)
class AudioInfo:
    seconds: float
    channels: int


def meeting_audio_info(data: bytes, *, flac: bool) -> AudioInfo:
    """Length and channels of a meeting recording (FLAC or WAV), or raises ApiError. The app sends
    one channel (its microphone with the computer's audio mixed in); older apps sent the two as
    separate channels."""
    info = _flac_info(data) if flac else _wav_info(data)
    if info.channels not in (1, 2):
        raise ApiError(400, "invalid_audio", "Meeting recordings need one or two channels.")
    if info.seconds > MAX_MEETING_SECONDS:
        raise ApiError(413, "too_long", "Meeting recordings can be at most 4 hours long.")
    return info


def _wav_info(data: bytes) -> AudioInfo:
    try:
        with wave.open(io.BytesIO(data)) as recording:
            frames = recording.getnframes()
            rate = recording.getframerate()
            channels = recording.getnchannels()
            bytes_per_frame = channels * recording.getsampwidth()
    except (wave.Error, EOFError) as error:
        raise ApiError(400, "invalid_audio", "The recording isn't a valid WAV file.") from error
    if rate <= 0 or bytes_per_frame <= 0:
        raise ApiError(400, "invalid_audio", "The recording has no sample rate.")
    frames_in_upload = max(len(data) - _WAV_HEADER_BYTES, 0) / bytes_per_frame
    return AudioInfo(seconds=max(frames, frames_in_upload) / rate, channels=channels)


def _flac_info(data: bytes) -> AudioInfo:
    """Reads the FLAC STREAMINFO block ("fLaC", a block header, then sample rate (20 bits),
    channels - 1 (3), bits per sample - 1 (5) and total samples (36) at bytes 18..26), and counts
    the samples in the frames that follow.

    Usage and the 4-hour limit go by the larger of the two: a header claiming 1 second in front of
    hours of audio still counts as hours, because the whole upload goes to the provider."""
    invalid = ApiError(400, "invalid_audio", "The recording isn't a valid FLAC file.")
    if len(data) < 42 or data[:4] != b"fLaC" or data[4] & 0x7F != 0:
        raise invalid
    if int.from_bytes(data[5:8], "big") < 34:
        raise invalid
    bits = int.from_bytes(data[18:26], "big")
    stream = _Stream(
        rate=bits >> 44,
        channels=((bits >> 41) & 0x7) + 1,
        bits_per_sample=((bits >> 36) & 0x1F) + 1,
    )
    claimed = bits & 0xF_FFFF_FFFF  # 0 means "unknown"
    if stream.rate == 0:
        raise invalid
    total = max(claimed, _counted_samples(data, stream))
    if total == 0:
        raise ApiError(400, "invalid_audio", "The recording is empty.")
    return AudioInfo(seconds=total / stream.rate, channels=stream.channels)


# FLAC frames (https://xiph.org/flac/format.html#frame_header). Every frame starts with a header
# saying how many samples it holds, protected by a CRC-8, so a recording's real length can be
# counted without decoding the audio. A decoder finds frames the same way, so none can hide.


@dataclass(frozen=True)
class _Stream:
    rate: int
    channels: int
    bits_per_sample: int


_BLOCK_SIZES = {1: 192} | {n: 576 << (n - 2) for n in range(2, 6)}
_BLOCK_SIZES |= {n: 256 << (n - 8) for n in range(8, 16)}
_SAMPLE_RATES = {1: 88_200, 2: 176_400, 3: 192_000, 4: 8_000, 5: 16_000, 6: 22_050}
_SAMPLE_RATES |= {7: 24_000, 8: 32_000, 9: 44_100, 10: 48_000, 11: 96_000}
_SAMPLE_SIZES = {1: 8, 2: 12, 4: 16, 5: 20, 6: 24, 7: 32}


def _crc8_table() -> list[int]:
    table = []
    for byte in range(256):
        crc = byte
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
        table.append(crc)
    return table


_CRC8 = _crc8_table()


def _crc8(data: bytes) -> int:
    crc = 0
    for byte in data:
        crc = _CRC8[crc ^ byte]
    return crc


def _counted_samples(data: bytes, stream: _Stream) -> int:
    """Adds up the block sizes of all frame headers after the metadata blocks."""
    invalid = ApiError(400, "invalid_audio", "The recording has no audio frames.")
    start = 4
    while True:  # skip the metadata blocks (STREAMINFO, and maybe tags, padding, pictures)
        if start + 4 > len(data):
            raise invalid
        last = data[start] & 0x80
        start += 4 + int.from_bytes(data[start + 1 : start + 4], "big")
        if last:
            break
    # Every frame starts with the same sync code: 0xFFF8 (fixed block size) or 0xFFF9 (variable).
    sync = data[start : start + 2]
    if sync not in (b"\xff\xf8", b"\xff\xf9") or _frame_samples(data, start, stream) is None:
        raise invalid
    total = 0
    at = start
    while at != -1:
        # The sync code can also turn up inside audio data; the header checks reject those.
        total += _frame_samples(data, at, stream) or 0
        at = data.find(sync, at + 1)
    return total


def _frame_samples(data: bytes, at: int, stream: _Stream) -> int | None:
    """The block size of the frame whose header starts at `at`, or None if it isn't a valid one
    for this stream."""
    header = data[at : at + 16]  # the longest possible header
    if len(header) < 6:
        return None
    block_code, rate_code = header[2] >> 4, header[2] & 0x0F
    channel_code, size_code, reserved = header[3] >> 4, (header[3] >> 1) & 0x7, header[3] & 1
    channels = channel_code + 1 if channel_code < 8 else 2 if channel_code < 11 else None
    if block_code == 0 or rate_code == 15 or reserved or channels != stream.channels:
        return None
    if size_code and _SAMPLE_SIZES.get(size_code) != stream.bits_per_sample:
        return None
    # The frame (or first sample) number, coded like UTF-8 in 1 to 7 bytes.
    leading_ones = 8 - (~header[4] & 0xFF).bit_length()
    if leading_ones == 1 or leading_ones > 7:
        return None
    position = 4 + max(leading_ones, 1)
    if any(byte & 0xC0 != 0x80 for byte in header[5:position]):
        return None
    if block_code in (6, 7):
        size = block_code - 5
        block = int.from_bytes(header[position : position + size], "big") + 1
        position += size
    else:
        block = _BLOCK_SIZES[block_code]
    if rate_code in (12, 13, 14):
        size = 1 if rate_code == 12 else 2
        value = int.from_bytes(header[position : position + size], "big")
        rate = value * {12: 1000, 13: 1, 14: 10}[rate_code]
        position += size
    else:
        rate = _SAMPLE_RATES.get(rate_code, stream.rate)  # 0: as in STREAMINFO
    if rate != stream.rate or position >= len(header):
        return None
    return block if _crc8(header[:position]) == header[position] else None

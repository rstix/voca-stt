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
    two channels: the person's microphone, and their computer's audio (everyone else)."""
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
    """Reads the FLAC STREAMINFO block: "fLaC", a block header, then sample rate (20 bits),
    channels - 1 (3), bits per sample - 1 (5) and total samples (36) at bytes 18..26.

    The length here can't be checked against the data without decoding, so the server settles
    usage with the length the speech service measured afterwards (see `Reservation.settle`)."""
    invalid = ApiError(400, "invalid_audio", "The recording isn't a valid FLAC file.")
    if len(data) < 42 or data[:4] != b"fLaC" or data[4] & 0x7F != 0:
        raise invalid
    if int.from_bytes(data[5:8], "big") < 34:
        raise invalid
    bits = int.from_bytes(data[18:26], "big")
    rate = bits >> 44
    channels = ((bits >> 41) & 0x7) + 1
    total = bits & 0xF_FFFF_FFFF
    if rate == 0 or total == 0:
        raise ApiError(400, "invalid_audio", "The recording doesn't say how long it is.")
    return AudioInfo(seconds=total / rate, channels=channels)

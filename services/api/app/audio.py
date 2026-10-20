"""Checks uploaded recordings before they are sent to a speech provider."""

import io
import wave

from .errors import ApiError

# The desktop app caps recordings at 5 minutes; allow a little slack.
MAX_SECONDS = 5 * 60 + 10
# Size of a plain PCM WAV header, as the desktop app writes it.
_WAV_HEADER_BYTES = 44


def wav_duration(data: bytes) -> float:
    """Returns the length of a PCM WAV recording in seconds, or raises ApiError.

    Usage is billed on this, so it doesn't trust the header alone: a header claiming 1 second in
    front of 5 minutes of audio still counts as 5 minutes (the whole upload goes to the provider).
    """
    try:
        with wave.open(io.BytesIO(data)) as recording:
            frames = recording.getnframes()
            rate = recording.getframerate()
            bytes_per_frame = recording.getnchannels() * recording.getsampwidth()
    except (wave.Error, EOFError) as error:
        raise ApiError(400, "invalid_audio", "The recording isn't a valid WAV file.") from error
    if rate <= 0 or bytes_per_frame <= 0:
        raise ApiError(400, "invalid_audio", "The recording has no sample rate.")
    frames_in_upload = max(len(data) - _WAV_HEADER_BYTES, 0) / bytes_per_frame
    seconds = max(frames, frames_in_upload) / rate
    if seconds > MAX_SECONDS:
        raise ApiError(413, "too_long", "Recordings can be at most 5 minutes long.")
    return seconds

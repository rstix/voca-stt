"""Checks uploaded recordings before they are sent to a speech provider."""

import io
import wave

from .errors import ApiError

# The desktop app caps recordings at 5 minutes; allow a little slack.
MAX_SECONDS = 5 * 60 + 10


def wav_duration(data: bytes) -> float:
    """Returns the length of a PCM WAV recording in seconds, or raises ApiError."""
    try:
        with wave.open(io.BytesIO(data)) as recording:
            frames = recording.getnframes()
            rate = recording.getframerate()
    except (wave.Error, EOFError) as error:
        raise ApiError(400, "invalid_audio", "The recording isn't a valid WAV file.") from error
    if rate <= 0:
        raise ApiError(400, "invalid_audio", "The recording has no sample rate.")
    seconds = frames / rate
    if seconds > MAX_SECONDS:
        raise ApiError(413, "too_long", "Recordings can be at most 5 minutes long.")
    return seconds

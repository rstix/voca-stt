import io
import logging
import math
import struct
import wave
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from app.audio import meeting_audio_info
from app.errors import ApiError
from app.main import create_app
from app.providers import MeetingTranscript, ProviderError, Segment
from app.providers.fake import FakeProvider

from .conftest import OTHER_TOKEN, auth, make_settings

FIXTURES = Path(__file__).parent / "fixtures"


def flac_file(
    seconds: float, channels: int = 2, rate: int = 16_000, claimed: float | None = None
) -> bytes:
    """A FLAC stream as far as the server reads it: "fLaC", a STREAMINFO block saying `claimed`
    seconds (default: the real length), then a frame header for every 4096 samples of `seconds`.
    The frames have no real audio in them; the server doesn't decode it."""
    total = int(seconds * rate)
    stated = total if claimed is None else int(claimed * rate)
    return streaminfo(stated, channels, rate, last=True) + frames(total, channels)


def streaminfo(total: int, channels: int, rate: int, *, last: bool) -> bytes:
    bits = (rate << 44) | ((channels - 1) << 41) | ((16 - 1) << 36) | total
    block = (
        (4096).to_bytes(2, "big") * 2  # min/max block size
        + bytes(6)  # min/max frame size (unknown)
        + bits.to_bytes(8, "big")
        + bytes(16)  # MD5
    )
    return b"fLaC" + bytes([0x80 if last else 0]) + len(block).to_bytes(3, "big") + block


def frames(total: int, channels: int) -> bytes:
    out = []
    for number, start in enumerate(range(0, total, 4096)):
        block = min(4096, total - start)
        out.append(frame_header(number, block, channels) + bytes(8))  # + stand-in audio
    return b"".join(out)


def frame_header(number: int, block: int, channels: int) -> bytes:
    """A fixed-block-size frame header: 4096 samples (code 12) or, for the last, any count (code
    7, then the count - 1). Sample rate and size are "as in STREAMINFO" and 16 bits."""
    code, extra = (12, b"") if block == 4096 else (7, (block - 1).to_bytes(2, "big"))
    header = bytes([0xFF, 0xF8, code << 4, ((channels - 1) << 4) | (4 << 1)])
    header += utf8_number(number) + extra
    return header + bytes([crc8(header)])


def utf8_number(n: int) -> bytes:
    if n < 0x80:
        return bytes([n])
    length = next(size for size, limit in ((2, 1 << 11), (3, 1 << 16), (4, 1 << 21)) if n < limit)
    tail = [0x80 | (n >> (6 * i) & 0x3F) for i in reversed(range(length - 1))]
    return bytes([(0xFF << (8 - length) & 0xFF) | n >> (6 * (length - 1))] + tail)


def crc8(data: bytes) -> int:
    crc = 0
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = ((crc << 1) ^ 0x07) & 0xFF if crc & 0x80 else (crc << 1) & 0xFF
    return crc


def stereo_wav(seconds: float, rate: int = 16_000) -> bytes:
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as recording:
        recording.setnchannels(2)
        recording.setsampwidth(2)
        recording.setframerate(rate)
        frames = int(seconds * rate)
        tone = (int(3000 * math.sin(2 * math.pi * 440 * i / rate)) for i in range(frames))
        recording.writeframes(b"".join(struct.pack("<hh", s, 0) for s in tone))
    return buffer.getvalue()


def post_meeting(
    client: TestClient, audio: bytes, content_type="audio/flac", language="cs", token=None
):
    return client.post(
        f"/v1/meetings?language={language}",
        content=audio,
        headers={**(auth(token) if token else auth()), "Content-Type": content_type},
    )


class MeetingProvider(FakeProvider):
    """Returns given segments, or raises, and reports a measured length."""

    def __init__(self, segments=(), measured: float | None = None, error=None):
        self.segments = list(segments)
        self.measured = measured
        self.error = error
        self.calls: list[dict] = []

    async def transcribe_meeting(self, audio, *, content_type, language, seconds):
        self.calls.append({"content_type": content_type, "language": language, "seconds": seconds})
        if self.error:
            raise self.error
        return MeetingTranscript(segments=self.segments, seconds=self.measured or seconds)


def test_reads_the_length_and_channels_of_flac_and_wav():
    info = meeting_audio_info(flac_file(3600.0), flac=True)
    assert (info.seconds, info.channels) == (3600.0, 2)
    info = meeting_audio_info(stereo_wav(1.5), flac=False)
    assert (info.seconds, info.channels) == (1.5, 2)


def test_counts_the_frames_of_a_real_flac_file():
    # 1.5 s of a tone, encoded by ffmpeg (with a tags block before the audio).
    real = (FIXTURES / "tone.flac").read_bytes()
    assert meeting_audio_info(real, flac=True).seconds == 1.5
    # The same file with a header claiming 0.1 s is still 1.5 s long.
    lying = bytearray(real)
    bits = int.from_bytes(lying[18:26], "big") & ~0xF_FFFF_FFFF | 1_600
    lying[18:26] = bits.to_bytes(8, "big")
    assert meeting_audio_info(bytes(lying), flac=True).seconds == 1.5


def test_a_flac_header_cant_under_report_the_length():
    info = meeting_audio_info(flac_file(30 * 60, claimed=1), flac=True)
    assert info.seconds == 30 * 60
    # A "1-second" header in front of 5 hours is still too long.
    with pytest.raises(ApiError) as caught:
        meeting_audio_info(flac_file(5 * 3600, claimed=60), flac=True)
    assert (caught.value.status, caught.value.code) == (413, "too_long")
    # Total samples 0 means "unknown" in FLAC: the frames say how long it is.
    assert meeting_audio_info(flac_file(90, claimed=0), flac=True).seconds == 90


def test_only_real_frame_headers_are_counted():
    # A frame header inside a metadata block (say, a picture) isn't audio.
    picture = frame_header(0, 4096, 2) * 3
    metadata = (
        streaminfo(16_000, 2, 16_000, last=False)
        + bytes([0x80 | 6])
        + len(picture).to_bytes(3, "big")
        + picture
    )
    # The sync code turning up inside the audio, without a valid header after it.
    fake = bytes([0xFF, 0xF8, 12 << 4, (1 << 4) | (4 << 1), 0x05, 0x00])
    data = metadata + frames(16_000, 2) + fake * 50
    assert meeting_audio_info(data, flac=True).seconds == 1.0


def test_the_limit_counts_the_real_length_before_transcribing():
    provider = MeetingProvider()
    settings = make_settings(daily_meeting_minutes=20)
    with TestClient(create_app(settings, provider)) as client:
        response = post_meeting(client, flac_file(30 * 60, claimed=1))
        assert response.status_code == 429
        assert response.json()["error"]["code"] == "daily_limit"
        assert provider.calls == []


def test_refuses_broken_too_long_or_odd_recordings():
    for data in (b"not audio", b"fLaC" + bytes(40), flac_file(0)):
        with pytest.raises(ApiError) as caught:
            meeting_audio_info(data, flac=True)
        assert caught.value.code == "invalid_audio"
    with pytest.raises(ApiError) as caught:
        meeting_audio_info(flac_file(5 * 3600), flac=True)
    assert (caught.value.status, caught.value.code) == (413, "too_long")
    with pytest.raises(ApiError) as caught:
        meeting_audio_info(flac_file(60, channels=4), flac=True)
    assert "one or two channels" in caught.value.message


def test_transcribes_a_meeting_with_speakers():
    segments = [
        Segment(start=0.5, end=2.0, channel=0, speaker=0, text="Ahoj, můžeme začít?"),
        Segment(start=2.5, end=5.0, channel=1, speaker=1, text="Jo."),
    ]
    provider = MeetingProvider(segments)
    with TestClient(create_app(make_settings(), provider)) as client:
        response = post_meeting(client, flac_file(600.0))
    assert response.status_code == 200
    assert response.json() == {
        "segments": [
            {"start": 0.5, "end": 2.0, "channel": 0, "speaker": 0, "text": "Ahoj, můžeme začít?"},
            {"start": 2.5, "end": 5.0, "channel": 1, "speaker": 1, "text": "Jo."},
        ],
        "language": "cs",
        "durationSeconds": 600.0,
        # The fake speech service costs nothing.
        "costUsd": None,
    }
    assert provider.calls == [{"content_type": "audio/flac", "language": "cs", "seconds": 600.0}]


class PricedProvider(MeetingProvider):
    name = "deepgram"


def test_says_what_a_meeting_cost():
    # Deepgram measured 9.5 minutes, on two channels, at $0.26 an hour each.
    provider = PricedProvider(measured=570.0)
    with TestClient(create_app(make_settings(), provider)) as client:
        response = post_meeting(client, flac_file(600.0))
    assert response.json()["costUsd"] == round(9.5 * 2 * 0.26 / 60, 4)

    # One channel (what the app sends now), at the plan's own price.
    settings = make_settings(DEEPGRAM_USD_PER_MINUTE=0.0036)
    with TestClient(create_app(settings, PricedProvider())) as client:
        response = post_meeting(client, flac_file(600.0, channels=1))
    assert response.json()["costUsd"] == round(10 * 0.0036, 4)


def test_accepts_wav_and_needs_a_token():
    with TestClient(create_app(make_settings(), FakeProvider())) as client:
        assert post_meeting(client, stereo_wav(2.0), content_type="audio/wav").status_code == 200
        unauthenticated = client.post("/v1/meetings?language=en", content=flac_file(60))
        assert unauthenticated.status_code == 401
        wrong_type = post_meeting(client, b"{}", content_type="application/json")
        assert wrong_type.status_code == 415


def test_meetings_have_their_own_daily_limit():
    # 30 minutes a day for meetings; dictation keeps its own allowance.
    with TestClient(create_app(make_settings(daily_meeting_minutes=30), FakeProvider())) as client:
        assert post_meeting(client, flac_file(20 * 60)).status_code == 200
        too_long = post_meeting(client, flac_file(20 * 60))
        assert too_long.status_code == 429
        assert too_long.json()["error"]["code"] == "daily_limit"
        me = client.get("/v1/me", headers=auth()).json()
        assert me["meetingMinutesUsedToday"] == 20.0
        assert me["minutesUsedToday"] == 0.0
        # Per person.
        assert post_meeting(client, flac_file(20 * 60), token=OTHER_TOKEN).status_code == 200


def test_usage_follows_the_length_the_speech_service_measured():
    # A header that under-reports the length doesn't get the meeting for free.
    provider = MeetingProvider(measured=30 * 60)
    with TestClient(create_app(make_settings(), provider)) as client:
        assert post_meeting(client, flac_file(60)).status_code == 200
        assert client.get("/v1/me", headers=auth()).json()["meetingMinutesUsedToday"] == 30.0


def test_failed_meetings_are_not_counted():
    error = ProviderError("Deepgram is busy. Try again in a moment.", status=503, retryable=True)
    with TestClient(create_app(make_settings(), MeetingProvider(error=error))) as client:
        response = post_meeting(client, flac_file(600))
        assert response.status_code == 503
        assert response.json()["error"]["retryable"] is True
        assert client.get("/v1/me", headers=auth()).json()["meetingMinutesUsedToday"] == 0.0


def test_large_meetings_are_allowed_up_to_their_own_size_limit():
    settings = make_settings(max_upload_mb=0.001, max_meeting_mb=0.01)
    with TestClient(create_app(settings, FakeProvider())) as client:
        # Bigger than a dictation may be, within the meeting limit.
        assert post_meeting(client, flac_file(60) + bytes(5000)).status_code == 200
        too_large = post_meeting(client, flac_file(60) + bytes(20_000))
        assert too_large.status_code == 413


def test_meeting_text_never_reaches_the_logs(caplog):
    caplog.set_level(logging.DEBUG)
    with TestClient(create_app(make_settings(), FakeProvider())) as client:
        assert post_meeting(client, flac_file(90)).status_code == 200
    assert "žluťoučký" not in caplog.text
    assert "Transcribed a 1.5-minute cs meeting (3 segments) for roman" in caplog.text

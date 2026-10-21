import io
import logging
import math
import struct
import wave

import pytest
from fastapi.testclient import TestClient

from app.audio import meeting_audio_info
from app.errors import ApiError
from app.main import create_app
from app.providers import MeetingTranscript, ProviderError, Segment
from app.providers.fake import FakeProvider

from .conftest import OTHER_TOKEN, auth, make_settings


def flac_header(seconds: float, channels: int = 2, rate: int = 16_000) -> bytes:
    """A FLAC stream start: "fLaC" and a STREAMINFO block (enough for the server's checks)."""
    total = int(seconds * rate)
    bits = (rate << 44) | ((channels - 1) << 41) | ((16 - 1) << 36) | total
    streaminfo = (
        (4096).to_bytes(2, "big") * 2  # min/max block size
        + bytes(6)  # min/max frame size (unknown)
        + bits.to_bytes(8, "big")
        + bytes(16)  # MD5
    )
    return b"fLaC" + bytes([0x80]) + len(streaminfo).to_bytes(3, "big") + streaminfo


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
    info = meeting_audio_info(flac_header(3600.0), flac=True)
    assert (info.seconds, info.channels) == (3600.0, 2)
    info = meeting_audio_info(stereo_wav(1.5), flac=False)
    assert (info.seconds, info.channels) == (1.5, 2)


def test_refuses_broken_too_long_or_odd_recordings():
    for data in (b"not audio", b"fLaC" + bytes(40), flac_header(0)):
        with pytest.raises(ApiError) as caught:
            meeting_audio_info(data, flac=True)
        assert caught.value.code == "invalid_audio"
    with pytest.raises(ApiError) as caught:
        meeting_audio_info(flac_header(5 * 3600), flac=True)
    assert (caught.value.status, caught.value.code) == (413, "too_long")
    with pytest.raises(ApiError) as caught:
        meeting_audio_info(flac_header(60, channels=4), flac=True)
    assert "one or two channels" in caught.value.message


def test_transcribes_a_meeting_with_speakers():
    segments = [
        Segment(start=0.5, end=2.0, channel=0, speaker=0, text="Ahoj, můžeme začít?"),
        Segment(start=2.5, end=5.0, channel=1, speaker=1, text="Jo."),
    ]
    provider = MeetingProvider(segments)
    with TestClient(create_app(make_settings(), provider)) as client:
        response = post_meeting(client, flac_header(600.0))
    assert response.status_code == 200
    assert response.json() == {
        "segments": [
            {"start": 0.5, "end": 2.0, "channel": 0, "speaker": 0, "text": "Ahoj, můžeme začít?"},
            {"start": 2.5, "end": 5.0, "channel": 1, "speaker": 1, "text": "Jo."},
        ],
        "language": "cs",
        "durationSeconds": 600.0,
    }
    assert provider.calls == [{"content_type": "audio/flac", "language": "cs", "seconds": 600.0}]


def test_accepts_wav_and_needs_a_token():
    with TestClient(create_app(make_settings(), FakeProvider())) as client:
        assert post_meeting(client, stereo_wav(2.0), content_type="audio/wav").status_code == 200
        unauthenticated = client.post("/v1/meetings?language=en", content=flac_header(60))
        assert unauthenticated.status_code == 401
        wrong_type = post_meeting(client, b"{}", content_type="application/json")
        assert wrong_type.status_code == 415


def test_meetings_have_their_own_daily_limit():
    # 30 minutes a day for meetings; dictation keeps its own allowance.
    with TestClient(create_app(make_settings(daily_meeting_minutes=30), FakeProvider())) as client:
        assert post_meeting(client, flac_header(20 * 60)).status_code == 200
        too_long = post_meeting(client, flac_header(20 * 60))
        assert too_long.status_code == 429
        assert too_long.json()["error"]["code"] == "daily_limit"
        me = client.get("/v1/me", headers=auth()).json()
        assert me["meetingMinutesUsedToday"] == 20.0
        assert me["minutesUsedToday"] == 0.0
        # Per person.
        assert post_meeting(client, flac_header(20 * 60), token=OTHER_TOKEN).status_code == 200


def test_usage_follows_the_length_the_speech_service_measured():
    # A header that under-reports the length doesn't get the meeting for free.
    provider = MeetingProvider(measured=30 * 60)
    with TestClient(create_app(make_settings(), provider)) as client:
        assert post_meeting(client, flac_header(60)).status_code == 200
        assert client.get("/v1/me", headers=auth()).json()["meetingMinutesUsedToday"] == 30.0


def test_failed_meetings_are_not_counted():
    error = ProviderError("Deepgram is busy. Try again in a moment.", status=503, retryable=True)
    with TestClient(create_app(make_settings(), MeetingProvider(error=error))) as client:
        response = post_meeting(client, flac_header(600))
        assert response.status_code == 503
        assert response.json()["error"]["retryable"] is True
        assert client.get("/v1/me", headers=auth()).json()["meetingMinutesUsedToday"] == 0.0


def test_large_meetings_are_allowed_up_to_their_own_size_limit():
    settings = make_settings(max_upload_mb=0.001, max_meeting_mb=0.01)
    with TestClient(create_app(settings, FakeProvider())) as client:
        # Bigger than a dictation may be, within the meeting limit.
        assert post_meeting(client, flac_header(60) + bytes(5000)).status_code == 200
        too_large = post_meeting(client, flac_header(60) + bytes(20_000))
        assert too_large.status_code == 413


def test_meeting_text_never_reaches_the_logs(caplog):
    caplog.set_level(logging.DEBUG)
    with TestClient(create_app(make_settings(), FakeProvider())) as client:
        assert post_meeting(client, flac_header(90)).status_code == 200
    assert "žluťoučký" not in caplog.text
    assert "Transcribed a 1.5-minute cs meeting (3 segments) for roman" in caplog.text

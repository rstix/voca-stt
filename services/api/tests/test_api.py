import logging
import struct

import pytest
from fastapi.testclient import TestClient

from app import limits
from app.errors import ApiError
from app.limits import UsageLimiter
from app.main import create_app
from app.providers import ProviderError, Transcript
from app.providers.fake import FakeProvider

from .conftest import OTHER_TOKEN, auth, make_settings, make_wav

WAV = {"Content-Type": "audio/wav"}


def post_recording(client: TestClient, audio: bytes, language: str = "en", **headers: str):
    return client.post(
        f"/v1/transcriptions?language={language}",
        content=audio,
        headers={**auth(), **WAV, **headers},
    )


class RecordingProvider:
    """Records calls and returns a fixed transcript, or raises a given error."""

    name = "stub"

    def __init__(self, error: ProviderError | None = None):
        self.error = error
        self.calls: list[dict] = []
        self.warmups = 0

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        self.calls.append({"bytes": len(audio), "language": language, "seconds": seconds})
        if self.error:
            raise self.error
        return Transcript(text="  hello there  ")

    async def warmup(self) -> None:
        self.warmups += 1

    async def aclose(self) -> None:
        return None


def test_health_needs_no_token(client: TestClient):
    assert client.get("/health").json() == {"status": "ok"}


def test_requests_without_a_valid_token_are_rejected(client: TestClient):
    missing = client.get("/v1/me")
    assert missing.status_code == 401
    assert missing.json()["error"]["code"] == "unauthorized"

    wrong = client.get("/v1/me", headers=auth("voca_not-a-real-token"))
    assert wrong.status_code == 401

    other_scheme = client.get("/v1/me", headers={"Authorization": "Basic abc"})
    assert other_scheme.status_code == 401


def test_me_reports_the_user_and_todays_usage(client: TestClient):
    assert client.get("/v1/me", headers=auth(OTHER_TOKEN)).json() == {
        "user": "anna",
        "minutesUsedToday": 0.0,
        "dailyLimitMinutes": 60.0,
        "meetingMinutesUsedToday": 0.0,
        "dailyMeetingLimitMinutes": 240.0,
    }


def test_transcribes_a_recording():
    provider = RecordingProvider()
    with TestClient(create_app(make_settings(), provider)) as client:
        response = post_recording(client, make_wav(3.0), language="cs")
        assert response.status_code == 200
        assert response.json() == {"text": "hello there", "language": "cs", "durationSeconds": 3.0}
        assert provider.calls == [{"bytes": len(make_wav(3.0)), "language": "cs", "seconds": 3.0}]

        usage = client.get("/v1/me", headers=auth()).json()
        assert usage["minutesUsedToday"] == 0.1


def test_fake_provider_returns_text_in_the_chosen_language(client: TestClient):
    text = post_recording(client, make_wav(1.0), language="cs").json()["text"]
    assert "žluťoučký kůň" in text


def test_near_empty_recordings_skip_the_provider():
    provider = RecordingProvider()
    with TestClient(create_app(make_settings(), provider)) as client:
        response = post_recording(client, make_wav(0.05))
        assert response.status_code == 200
        assert response.json()["text"] == ""
        assert provider.calls == []


def test_rejects_uploads_that_are_not_wav(client: TestClient):
    wrong_type = post_recording(client, make_wav(1.0), **{"Content-Type": "audio/mpeg"})
    assert wrong_type.status_code == 415

    not_wav = post_recording(client, b"definitely not a wav file")
    assert not_wav.status_code == 400
    assert not_wav.json()["error"]["code"] == "invalid_audio"


def test_rejects_unknown_languages(client: TestClient):
    response = post_recording(client, make_wav(1.0), language="de")
    assert response.status_code == 400
    assert response.json()["error"]["code"] == "bad_request"


def test_rejects_uploads_over_the_size_limit():
    settings = make_settings(max_upload_mb=0.01)  # ~10 KB
    with TestClient(create_app(settings, FakeProvider())) as client:
        response = post_recording(client, make_wav(2.0))  # ~64 KB
        assert response.status_code == 413
        assert response.json()["error"]["code"] == "too_large"


def test_rejects_recordings_longer_than_five_minutes(client: TestClient):
    response = post_recording(client, make_wav(311, rate=1000))
    assert response.status_code == 413
    assert response.json()["error"]["code"] == "too_long"


def test_daily_limit_blocks_further_dictation():
    settings = make_settings(daily_limit_minutes=0.05)  # 3 seconds
    with TestClient(create_app(settings, FakeProvider())) as client:
        assert post_recording(client, make_wav(2.0)).status_code == 200
        # One second is left, so a two-second recording doesn't fit.
        too_long = post_recording(client, make_wav(2.0))
        assert too_long.status_code == 429
        assert too_long.json()["error"] == {
            "code": "daily_limit",
            "message": "Longer than the 1 second of dictation you have left today. "
            "Resets at midnight UTC.",
            "retryable": False,
        }
        assert post_recording(client, make_wav(1.0)).status_code == 200
        used_up = post_recording(client, make_wav(0.5))
        assert used_up.status_code == 429
        assert used_up.json()["error"] == {
            "code": "daily_limit",
            "message": "You've used today's 0.05 minutes of dictation. "
            "The limit resets at midnight UTC.",
            "retryable": False,
        }
        # Limits are per person.
        other = client.post(
            "/v1/transcriptions?language=en",
            content=make_wav(1.0),
            headers={**auth(OTHER_TOKEN), **WAV},
        )
        assert other.status_code == 200


def test_usage_is_billed_on_the_audio_sent_not_the_header():
    audio = bytearray(make_wav(6.0))
    # Make the WAV header claim one second of audio in front of six.
    audio[40:44] = struct.pack("<I", 16_000 * 2)
    provider = RecordingProvider()
    with TestClient(create_app(make_settings(), provider)) as client:
        assert post_recording(client, bytes(audio)).status_code == 200
        assert provider.calls[0]["seconds"] == 6.0
        assert client.get("/v1/me", headers=auth()).json()["minutesUsedToday"] == 0.1


def test_requests_per_minute_limit():
    settings = make_settings(requests_per_minute=1)
    with TestClient(create_app(settings, FakeProvider())) as client:
        assert post_recording(client, make_wav(1.0)).status_code == 200
        limited = post_recording(client, make_wav(1.0))
        assert limited.status_code == 429
        assert limited.json()["error"]["code"] == "rate_limited"
        # Retrying right away would only hit the limit again.
        assert limited.json()["error"]["retryable"] is False


def test_provider_errors_are_passed_on_with_their_message():
    error = ProviderError("Deepgram is busy. Try again in a moment.", status=503, retryable=True)
    provider = RecordingProvider(error)
    with TestClient(create_app(make_settings(), provider)) as client:
        response = post_recording(client, make_wav(1.0))
        assert response.status_code == 503
        assert response.json()["error"] == {
            "code": "provider_error",
            "message": "Deepgram is busy. Try again in a moment.",
            "retryable": True,
        }
        # Failed transcriptions don't count against the daily limit.
        assert client.get("/v1/me", headers=auth()).json()["minutesUsedToday"] == 0.0


def test_usage_still_counts_when_the_provider_may_have_billed():
    error = ProviderError(
        "Deepgram took too long.", status=504, retryable=False, may_be_billed=True
    )
    with TestClient(create_app(make_settings(), RecordingProvider(error))) as client:
        assert post_recording(client, make_wav(6.0)).status_code == 504
        assert client.get("/v1/me", headers=auth()).json()["minutesUsedToday"] == 0.1


def test_limit_messages_fit_the_dictation_pill():
    # The app's pill shows about 85 characters; longer messages are cut off.
    limiter = UsageLimiter(daily_limit_minutes=60, requests_per_minute=1)
    limiter.reserve("roman", 60 * 60 - 59.5)
    with pytest.raises(ApiError) as too_long:
        limiter.reserve("roman", 60)
    assert "the 59 seconds of dictation" in too_long.value.message
    limiter.reserve("roman", 59.5)
    with pytest.raises(ApiError) as used_up:
        limiter.reserve("roman", 1)
    for error in (too_long.value, used_up.value):
        assert len(error.message) <= 85, error.message


def test_remaining_time_is_rounded_down():
    assert limits._duration(1.9) == "1 second"
    assert limits._duration(59.9) == "59 seconds"
    assert limits._duration(60) == "1 minute"
    assert limits._duration(149.9) == "2.4 minutes"
    assert limits._duration(3600) == "60 minutes"


def test_warmup_readies_the_provider_for_signed_in_users():
    provider = RecordingProvider()
    settings = make_settings(requests_per_minute=1)
    with TestClient(create_app(settings, provider)) as client:
        assert client.post("/v1/warmup").status_code == 401
        assert provider.warmups == 0

        response = client.post("/v1/warmup", headers=auth())
        assert response.status_code == 204
        assert response.content == b""
        assert provider.warmups == 1
        # Warmups don't use up the dictation limits.
        assert post_recording(client, make_wav(1.0)).status_code == 200
        assert client.get("/v1/me", headers=auth()).json()["minutesUsedToday"] == 0.0


def test_dictated_text_never_reaches_the_logs(caplog):
    caplog.set_level(logging.DEBUG)
    with TestClient(create_app(make_settings(), RecordingProvider())) as client:
        assert post_recording(client, make_wav(1.0)).status_code == 200
    assert "hello there" not in caplog.text
    assert "Transcribed 1.0 s of en audio for roman" in caplog.text

import asyncio
import json
import logging

import httpx2 as httpx
import pytest

from app.providers import ProviderError
from app.providers.deepgram import DeepgramProvider

AUDIO = b"RIFF....WAVE fake bytes"


def provider_with(handler, **options) -> DeepgramProvider:
    client = httpx.AsyncClient(transport=httpx.MockTransport(handler))
    return DeepgramProvider(api_key="dg-secret", model="nova-3", client=client, **options)


def transcribe(provider: DeepgramProvider, language: str = "cs") -> str:
    return asyncio.run(provider.transcribe(AUDIO, language=language, seconds=2.0)).text


def deepgram_answer(transcript: str) -> dict:
    return {
        "metadata": {"request_id": "abc", "duration": 2.0},
        "results": {
            "channels": [{"alternatives": [{"transcript": transcript, "confidence": 0.98}]}]
        },
    }


def test_sends_the_recording_with_model_language_and_key():
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json=deepgram_answer("Dobrý den."))

    assert transcribe(provider_with(handler)) == "Dobrý den."
    request = seen[0]
    assert request.method == "POST"
    assert request.url.host == "api.deepgram.com"
    assert request.url.path == "/v1/listen"
    assert dict(request.url.params) == {"model": "nova-3", "language": "cs", "smart_format": "true"}
    assert request.headers["Authorization"] == "Token dg-secret"
    assert request.headers["Content-Type"] == "audio/wav"
    assert request.content == AUDIO


def test_no_alternatives_means_no_text():
    def handler(_request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"results": {"channels": [{"alternatives": []}]}})

    assert transcribe(provider_with(handler)) == ""


@pytest.mark.parametrize(
    ("language", "said", "written"),
    [
        ("cs", "A 10 metrika může být kolik je errorů.", "A ten metrika může být kolik je errorů."),
        (
            "cs",
            "10 Sentinel, že jo. 10 kluk nám to řekne.",
            "Ten Sentinel, že jo. Ten kluk nám to řekne.",
        ),
        ("cs", "Nebo jaká by tady byl 10:10 selhání.", "Nebo jaká by tady byl ten ten selhání."),
        # Real numbers (Deepgram writes Czech ones as words anyway) stay as they are.
        (
            "cs",
            "Je to 100 dolarů, 10,5 procenta, v 10:30.",
            "Je to 100 dolarů, 10,5 procenta, v 10:30.",
        ),
        ("en", "I counted 10 of them.", "I counted 10 of them."),
    ],
)
def test_czech_ten_is_not_a_number(language, said, written):
    def handler(_request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json=deepgram_answer(said))

    assert transcribe(provider_with(handler), language=language) == written


def provider_error(status: int, body: dict | str | None = None) -> ProviderError:
    def handler(_request: httpx.Request) -> httpx.Response:
        if isinstance(body, dict):
            return httpx.Response(status, json=body, headers={"dg-request-id": "req-1"})
        return httpx.Response(status, text=body or "")

    with pytest.raises(ProviderError) as caught:
        transcribe(provider_with(handler))
    return caught.value


@pytest.mark.parametrize(
    ("status", "body", "expected_status", "retryable", "message_part"),
    [
        (
            401,
            {"err_code": "INVALID_AUTH", "err_msg": "Invalid credentials."},
            502,
            False,
            "DEEPGRAM_API_KEY",
        ),
        (402, {"err_msg": "Insufficient credits."}, 502, False, "out of credit"),
        (429, {"err_msg": "Too many requests."}, 503, True, "busy"),
        (
            400,
            {"err_code": "Bad Request", "err_msg": "Unsupported language."},
            422,
            False,
            "Unsupported language.",
        ),
        (400, "not json", 422, False, "couldn't process this recording."),
        (500, {"err_msg": "Internal error"}, 503, True, "having problems"),
    ],
)
def test_maps_deepgram_errors(status, body, expected_status, retryable, message_part):
    error = provider_error(status, body)
    assert error.status == expected_status
    assert error.retryable is retryable
    assert message_part in error.message
    assert "dg-secret" not in error.message


def test_unexpected_answer_shape_is_not_retryable():
    error = provider_error(200, {"results": "nope"})
    assert (error.status, error.retryable) == (502, False)


def test_only_connection_failures_are_retryable():
    # After a timeout or a dropped connection Deepgram may still be working on (and billing)
    # the request, so it isn't sent again. A refused connection never reached Deepgram.
    def failing_with(error_type):
        def handler(request: httpx.Request) -> httpx.Response:
            raise error_type("failed", request=request)

        return handler

    cases = [
        (httpx.ConnectError, 503, True, False),
        (httpx.ConnectTimeout, 503, True, False),
        (httpx.ReadTimeout, 504, False, True),
        (httpx.ReadError, 502, False, True),
        (httpx.RemoteProtocolError, 502, False, True),
    ]
    for error_type, status, retryable, may_be_billed in cases:
        with pytest.raises(ProviderError) as caught:
            transcribe(provider_with(failing_with(error_type)))
        error = caught.value
        assert (error.status, error.retryable, error.may_be_billed) == (
            status,
            retryable,
            may_be_billed,
        ), error_type


def test_error_details_are_logged_without_the_key(caplog):
    provider_error(400, {"err_msg": "Unsupported language."})
    assert "Unsupported language." in caplog.text
    assert "req-1" in caplog.text
    assert "dg-secret" not in caplog.text
    assert json.dumps(deepgram_answer("x"))  # helper stays serialisable


def test_uses_the_configured_region():
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json=deepgram_answer("Ahoj."))

    provider = provider_with(handler, base_url="https://api.eu.deepgram.com/")
    assert transcribe(provider) == "Ahoj."
    assert str(seen[0].url).startswith("https://api.eu.deepgram.com/v1/listen?")


def test_warmup_opens_the_connection_at_most_every_few_seconds(monkeypatch):
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json={"projects": []})

    now = [1000.0]
    monkeypatch.setattr("app.providers.deepgram.time.monotonic", lambda: now[0])
    provider = provider_with(handler)

    asyncio.run(provider.warmup())
    assert [(r.method, r.url.path) for r in seen] == [("GET", "/v1/projects")]
    assert seen[0].headers["authorization"] == "Token dg-secret"

    now[0] += 3  # someone else starts dictating right away: no second request
    asyncio.run(provider.warmup())
    assert len(seen) == 1

    now[0] += 10
    asyncio.run(provider.warmup())
    assert len(seen) == 2


def test_warmup_failures_are_ignored(caplog):
    def handler(request: httpx.Request) -> httpx.Response:
        raise httpx.ConnectError("refused", request=request)

    caplog.set_level(logging.INFO)
    asyncio.run(provider_with(handler).warmup())  # doesn't raise
    assert "Deepgram warmup failed: ConnectError" in caplog.text
    assert "dg-secret" not in caplog.text


def meeting(provider: DeepgramProvider, seconds: float = 120.0):
    return asyncio.run(
        provider.transcribe_meeting(
            b"fLaC...", content_type="audio/flac", language="cs", seconds=seconds
        )
    )


def test_meetings_ask_for_channels_speakers_and_utterances():
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(
            200,
            json={
                "metadata": {"request_id": "m1", "duration": 125.5},
                "results": {
                    "channels": [],
                    "utterances": [
                        {"start": 4.0, "end": 6.0, "channel": 1, "speaker": 1, "transcript": "Jo."},
                        {
                            "start": 0.5,
                            "end": 2.0,
                            "channel": 0,
                            "speaker": 0,
                            "transcript": " Ahoj. ",
                        },
                        {"start": 6.5, "end": 7.0, "channel": 1, "speaker": 0, "transcript": ""},
                        {
                            "start": 8.0,
                            "end": 9.0,
                            "channel": 0,
                            "speaker": 0,
                            "transcript": "10 Sentinel.",
                        },
                    ],
                },
            },
        )

    result = meeting(provider_with(handler))
    query = seen[0].url.params
    assert query["multichannel"] == "true"
    assert query["diarize"] == "true"
    assert query["utterances"] == "true"
    assert query["language"] == "cs"
    assert seen[0].headers["content-type"] == "audio/flac"
    # In time order, trimmed, empty ones dropped; the length Deepgram measured.
    assert [(s.start, s.channel, s.speaker, s.text) for s in result.segments] == [
        (0.5, 0, 0, "Ahoj."),
        (4.0, 1, 1, "Jo."),
        (8.0, 0, 0, "Ten Sentinel."),
    ]
    assert result.seconds == 125.5


def test_a_silent_meeting_has_no_segments():
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"metadata": {}, "results": {"channels": []}})

    result = meeting(provider_with(handler), seconds=30.0)
    assert (result.segments, result.seconds) == ([], 30.0)


def test_an_odd_meeting_answer_is_an_error():
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"results": {"utterances": [{"start": 1}]}})

    with pytest.raises(ProviderError) as caught:
        meeting(provider_with(handler))
    assert caught.value.status == 502

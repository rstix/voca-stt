"""Deepgram pre-recorded transcription: POST https://api.deepgram.com/v1/listen.

The recording is sent as-is (WAV) with the language chosen in the app. Deepgram's error details
are logged; the person dictating gets a short message saying what to do.
"""

import logging
import re
import time

import httpx2 as httpx

from . import MeetingTranscript, ProviderError, Segment, Transcript

log = logging.getLogger(__name__)

DEFAULT_BASE_URL = "https://api.deepgram.com"
# Keep an idle connection to Deepgram open this long (httpx's default is 5 s), so a dictation
# that follows a warmup, or another dictation, doesn't wait for a new connection.
KEEPALIVE_SECONDS = 60.0
# Meetings are long: Deepgram may need a few minutes for a couple of hours of audio.
MEETING_TIMEOUT = httpx.Timeout(900.0, connect=10.0)
# At most one warmup request in this many seconds, however often clients ask.
WARMUP_INTERVAL_SECONDS = 10.0


class DeepgramProvider:
    name = "deepgram"

    def __init__(
        self,
        *,
        api_key: str,
        model: str,
        base_url: str = DEFAULT_BASE_URL,
        client: httpx.AsyncClient | None = None,
    ):
        self._api_key = api_key
        self._model = model
        self._url = f"{base_url.rstrip('/')}/v1/listen"
        # A cheap, authenticated request that opens (and so warms) the connection.
        self._warmup_url = f"{base_url.rstrip('/')}/v1/projects"
        self._last_warmup: float | None = None
        self._client = client or httpx.AsyncClient(
            timeout=httpx.Timeout(60.0, connect=10.0),
            limits=httpx.Limits(keepalive_expiry=KEEPALIVE_SECONDS),
        )

    async def warmup(self) -> None:
        """Opens the connection to Deepgram (DNS, TCP and TLS) while the person is still
        speaking, so the transcription that follows can reuse it."""
        now = time.monotonic()
        if self._last_warmup is not None and now - self._last_warmup < WARMUP_INTERVAL_SECONDS:
            return
        self._last_warmup = now
        try:
            await self._client.get(
                self._warmup_url,
                headers={"Authorization": f"Token {self._api_key}"},
                timeout=5.0,
            )
        except httpx.HTTPError as error:
            # Not a problem by itself: the transcription will connect, or report the failure.
            log.info("Deepgram warmup failed: %s", type(error).__name__)

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        params = {"model": self._model, "language": language, "smart_format": "true"}
        response = await self._listen(audio, "audio/wav", params)
        return Transcript(text=_fixed(_transcript_text(response), language))

    async def transcribe_meeting(
        self, audio: bytes, *, content_type: str, language: str, seconds: float
    ) -> MeetingTranscript:
        params = {
            "model": self._model,
            "language": language,
            "smart_format": "true",
            # Each channel on its own (the app sends one; older apps sent you and everyone else
            # as two), speakers told apart within each, and the text in utterances with times.
            "multichannel": "true",
            "diarize": "true",
            "utterances": "true",
        }
        response = await self._listen(audio, content_type, params, timeout=MEETING_TIMEOUT)
        return _meeting_transcript(response, language=language, fallback_seconds=seconds)

    async def _listen(
        self,
        audio: bytes,
        content_type: str,
        params: dict[str, str],
        timeout: httpx.Timeout | None = None,
    ) -> httpx.Response:
        """Sends a recording to /v1/listen. Raises ProviderError with a message for the person
        dictating if Deepgram can't be reached or refuses it."""
        headers = {"Authorization": f"Token {self._api_key}", "Content-Type": content_type}
        options = {"timeout": timeout} if timeout else {}
        try:
            response = await self._client.post(
                self._url, params=params, headers=headers, content=audio, **options
            )
        except (httpx.ConnectError, httpx.ConnectTimeout) as error:
            # The request never reached Deepgram, so sending it again is safe.
            log.warning("Couldn't connect to Deepgram: %s", type(error).__name__)
            raise ProviderError(
                "Couldn't reach Deepgram. Try again.", status=503, retryable=True
            ) from error
        except httpx.TimeoutException as error:
            # Deepgram may still have processed (and billed) it: don't retry automatically.
            raise ProviderError(
                "Deepgram took too long to answer. Try again.",
                status=504,
                retryable=False,
                may_be_billed=True,
            ) from error
        except httpx.HTTPError as error:
            # The connection broke mid-request: Deepgram may have processed it, as above.
            log.warning("Deepgram request failed: %s", type(error).__name__)
            raise ProviderError(
                "The connection to Deepgram dropped. Try again.",
                status=502,
                retryable=False,
                may_be_billed=True,
            ) from error

        if response.status_code != 200:
            raise _error_for(response)
        return response

    async def aclose(self) -> None:
        await self._client.aclose()


# Deepgram formats the English number "ten" as 10 even in Czech, where "ten" means "that": "ten
# Sentinel" came back as "10 Sentinel", and "ten ten" as "10:10". Czech numbers stay words ("pět",
# "deset"), so in Czech a 10 (or 10:10) standing on its own was "ten".
_CZECH_TEN = re.compile(r"(?<![\d.,:])\b10(?::10)?\b(?![.,:]?\d)")
_SENTENCE_START = re.compile(r"(?:^|[.!?…]\s+)$")


def _fixed(text: str, language: str) -> str:
    """Undoes formatting Deepgram gets wrong for a language."""
    if language != "cs":
        return text

    def ten(match: re.Match[str]) -> str:
        words = "ten ten" if ":" in match.group() else "ten"
        at_start = _SENTENCE_START.search(text, 0, match.start()) is not None
        return words.capitalize() if at_start else words

    return _CZECH_TEN.sub(ten, text)


def _transcript_text(response: httpx.Response) -> str:
    try:
        body = response.json()
        alternatives = body["results"]["channels"][0]["alternatives"]
        return str(alternatives[0]["transcript"]) if alternatives else ""
    except (ValueError, KeyError, IndexError, TypeError) as error:
        log.error("Unexpected Deepgram response shape (request %s)", _request_id(response))
        raise ProviderError(
            "Deepgram sent an unexpected answer. Try again.", status=502, retryable=False
        ) from error


def _meeting_transcript(
    response: httpx.Response, *, language: str, fallback_seconds: float
) -> MeetingTranscript:
    """Turns Deepgram's utterances into segments, in time order. Each utterance carries its
    channel and (with diarize) its speaker."""
    try:
        body = response.json()
        segments = [
            Segment(
                start=float(utterance["start"]),
                end=float(utterance["end"]),
                channel=int(utterance.get("channel", 0)),
                speaker=int(utterance.get("speaker", 0)),
                text=_fixed(str(utterance["transcript"]).strip(), language),
            )
            for utterance in body["results"].get("utterances") or []
        ]
        seconds = float(body.get("metadata", {}).get("duration", fallback_seconds))
    except (ValueError, KeyError, TypeError, AttributeError) as error:
        log.error("Unexpected Deepgram response shape (request %s)", _request_id(response))
        raise ProviderError(
            "Deepgram sent an unexpected answer. Try again.", status=502, retryable=False
        ) from error
    segments = sorted((s for s in segments if s.text), key=lambda s: (s.start, s.channel))
    return MeetingTranscript(segments=segments, seconds=seconds)


def _error_for(response: httpx.Response) -> ProviderError:
    status = response.status_code
    detail = _error_detail(response)
    log.warning(
        "Deepgram returned %s (request %s): %s", status, _request_id(response), detail or "-"
    )
    if status in (401, 403):
        return ProviderError(
            "The server's Deepgram API key was rejected. Check DEEPGRAM_API_KEY on the server.",
            status=502,
            retryable=False,
        )
    if status == 402:
        return ProviderError("The Deepgram account is out of credit.", status=502, retryable=False)
    if status == 429:
        return ProviderError("Deepgram is busy. Try again in a moment.", status=503, retryable=True)
    if 400 <= status < 500:
        reason = f": {detail}" if detail else "."
        return ProviderError(
            f"Deepgram couldn't process this recording{reason}", status=422, retryable=False
        )
    return ProviderError("Deepgram is having problems. Try again.", status=503, retryable=True)


def _error_detail(response: httpx.Response) -> str:
    """Deepgram's own error message, if the body has one. Never contains audio or text."""
    try:
        body = response.json()
    except ValueError:
        return ""
    if not isinstance(body, dict):
        return ""
    for key in ("err_msg", "message", "reason"):
        if isinstance(body.get(key), str):
            return body[key][:200]
    return ""


def _request_id(response: httpx.Response) -> str:
    return response.headers.get("dg-request-id", "-")

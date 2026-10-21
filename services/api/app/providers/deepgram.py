"""Deepgram pre-recorded transcription: POST https://api.deepgram.com/v1/listen.

The recording is sent as-is (WAV) with the language chosen in the app. Deepgram's error details
are logged; the person dictating gets a short message saying what to do.
"""

import logging

import httpx2 as httpx

from . import ProviderError, Transcript

log = logging.getLogger(__name__)

DEFAULT_BASE_URL = "https://api.deepgram.com"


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
        self._client = client or httpx.AsyncClient(timeout=httpx.Timeout(60.0, connect=10.0))

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        params = {"model": self._model, "language": language, "smart_format": "true"}
        headers = {"Authorization": f"Token {self._api_key}", "Content-Type": "audio/wav"}
        try:
            response = await self._client.post(
                self._url, params=params, headers=headers, content=audio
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
        return Transcript(text=_transcript_text(response))

    async def aclose(self) -> None:
        await self._client.aclose()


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

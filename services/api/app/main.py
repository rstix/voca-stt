"""The Voca transcription API.

    GET  /health             liveness check, no auth
    GET  /v1/me              who the token belongs to, and today's usage
    POST /v1/transcriptions  WAV recording in, text out (?language=en|cs|es)

Every /v1 request needs `Authorization: Bearer <token>`. Audio and transcripts are never logged
or stored: the recording lives in memory for the length of the request.
"""

import logging
import time
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from typing import Annotated, Literal

from fastapi import Depends, FastAPI, Query, Request
from fastapi.exceptions import RequestValidationError
from pydantic import BaseModel, ConfigDict
from pydantic.alias_generators import to_camel

from .audio import wav_duration
from .auth import TokenRegistry, bearer_token
from .config import Settings
from .errors import ApiError, handle_api_error, handle_validation_error
from .limits import UsageLimiter
from .providers import ProviderError, SpeechProvider, create_provider

log = logging.getLogger("voca")

Language = Literal["en", "cs", "es"]
WAV_TYPES = {"audio/wav", "audio/x-wav", "audio/wave"}
# Shorter recordings can't contain a word; answer without paying for a provider call.
MIN_SECONDS = 0.1


class _Response(BaseModel):
    model_config = ConfigDict(alias_generator=to_camel, populate_by_name=True)


class TranscriptionResponse(_Response):
    text: str
    language: Language
    duration_seconds: float


class MeResponse(_Response):
    user: str
    minutes_used_today: float
    daily_limit_minutes: float


def create_app(settings: Settings | None = None, provider: SpeechProvider | None = None) -> FastAPI:
    settings = settings or Settings()
    provider = provider or create_provider(settings)
    tokens = TokenRegistry(settings.token_hashes())
    limiter = UsageLimiter(
        daily_limit_minutes=settings.daily_limit_minutes,
        requests_per_minute=settings.requests_per_minute,
    )

    @asynccontextmanager
    async def lifespan(_app: FastAPI) -> AsyncIterator[None]:
        log.info("Voca API ready (provider: %s, %d users)", provider.name, len(tokens))
        yield
        await provider.aclose()

    app = FastAPI(title="Voca API", version="0.1.0", lifespan=lifespan)
    app.add_exception_handler(ApiError, handle_api_error)
    app.add_exception_handler(RequestValidationError, handle_validation_error)

    def current_user(token: Annotated[str, Depends(bearer_token)]) -> str:
        user = tokens.user_for(token)
        if user is None:
            raise ApiError(
                401,
                "unauthorized",
                "The server didn't accept this access token. Check it in Voca Settings.",
            )
        return user

    User = Annotated[str, Depends(current_user)]

    @app.get("/health")
    def health() -> dict[str, str]:
        return {"status": "ok"}

    @app.post("/v1/warmup", status_code=204)
    async def warmup(user: User) -> None:
        """The app calls this when someone starts dictating, so the connection to the speech
        service is ready by the time the recording arrives. Answers 204 either way."""
        await provider.warmup()

    @app.get("/v1/me", response_model=MeResponse)
    def me(user: User) -> MeResponse:
        return MeResponse(
            user=user,
            minutes_used_today=round(limiter.minutes_used_today(user), 1),
            daily_limit_minutes=settings.daily_limit_minutes,
        )

    @app.post("/v1/transcriptions", response_model=TranscriptionResponse)
    async def transcribe(
        request: Request, user: User, language: Annotated[Language, Query()]
    ) -> TranscriptionResponse:
        content_type = request.headers.get("content-type", "").split(";")[0].strip().lower()
        if content_type not in WAV_TYPES:
            raise ApiError(415, "unsupported_media_type", "Send the recording as audio/wav.")
        limiter.admit(user)
        audio = await _read_body(request, settings.max_upload_bytes)
        seconds = wav_duration(audio)
        if seconds < MIN_SECONDS:
            return TranscriptionResponse(text="", language=language, duration_seconds=seconds)

        reservation = limiter.reserve(user, seconds)
        started = time.monotonic()
        try:
            transcript = await provider.transcribe(audio, language=language, seconds=seconds)
        except ProviderError as error:
            if not error.may_be_billed:
                reservation.release()
            raise ApiError(
                error.status, "provider_error", error.message, retryable=error.retryable
            ) from error
        log.info(
            "Transcribed %.1f s of %s audio for %s in %d ms",
            seconds,
            language,
            user,
            (time.monotonic() - started) * 1000,
        )
        return TranscriptionResponse(
            text=transcript.text.strip(), language=language, duration_seconds=round(seconds, 2)
        )

    return app


async def _read_body(request: Request, limit: int) -> bytes:
    declared = request.headers.get("content-length")
    if declared and declared.isdigit() and int(declared) > limit:
        raise _too_large()
    chunks: list[bytes] = []
    size = 0
    async for chunk in request.stream():
        size += len(chunk)
        if size > limit:
            raise _too_large()
        chunks.append(chunk)
    return b"".join(chunks)


def _too_large() -> ApiError:
    return ApiError(413, "too_large", "The recording is too large to upload.")

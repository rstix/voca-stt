"""The Voca transcription API.

    GET  /health             liveness check, no auth
    GET  /v1/me              who the token belongs to, and today's usage
    POST /v1/transcriptions  WAV recording in, text out (?language=en|cs|es)
    POST /v1/meetings        meeting recording (FLAC or WAV; you + everyone else) in,
                             segments with times and speakers out
    POST /v1/warmup          someone started dictating: get the speech service connection ready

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

from .audio import meeting_audio_info, wav_duration
from .auth import TokenRegistry, bearer_token
from .config import Settings
from .errors import ApiError, handle_api_error, handle_validation_error
from .limits import UsageLimiter
from .providers import ProviderError, SpeechProvider, create_provider

log = logging.getLogger("voca")

Language = Literal["en", "cs", "es"]
WAV_TYPES = {"audio/wav", "audio/x-wav", "audio/wave"}
FLAC_TYPES = {"audio/flac", "audio/x-flac"}
# Shorter recordings can't contain a word; answer without paying for a provider call.
MIN_SECONDS = 0.1


class _Response(BaseModel):
    model_config = ConfigDict(alias_generator=to_camel, populate_by_name=True)


class TranscriptionResponse(_Response):
    text: str
    language: Language
    duration_seconds: float


class MeetingSegment(_Response):
    start: float
    end: float
    # 0 for the app's one channel. Older apps sent two: 0 the person recording, 1 everyone else.
    channel: int
    speaker: int
    text: str


class MeetingResponse(_Response):
    segments: list[MeetingSegment]
    language: Language
    duration_seconds: float
    # What Deepgram charged, estimated (None without Deepgram, e.g. the fake provider).
    cost_usd: float | None = None


class MeResponse(_Response):
    user: str
    minutes_used_today: float
    daily_limit_minutes: float
    meeting_minutes_used_today: float
    daily_meeting_limit_minutes: float


def create_app(settings: Settings | None = None, provider: SpeechProvider | None = None) -> FastAPI:
    settings = settings or Settings()
    provider = provider or create_provider(settings)
    tokens = TokenRegistry(settings.token_hashes())
    limiter = UsageLimiter(
        daily_limit_minutes=settings.daily_limit_minutes,
        requests_per_minute=settings.requests_per_minute,
    )
    # Meetings have their own daily allowance, so one long meeting can't use up dictation.
    meeting_limiter = UsageLimiter(
        daily_limit_minutes=settings.daily_meeting_minutes,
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
            meeting_minutes_used_today=round(meeting_limiter.minutes_used_today(user), 1),
            daily_meeting_limit_minutes=settings.daily_meeting_minutes,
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

    @app.post("/v1/meetings", response_model=MeetingResponse)
    async def transcribe_meeting(
        request: Request, user: User, language: Annotated[Language, Query()]
    ) -> MeetingResponse:
        content_type = request.headers.get("content-type", "").split(";")[0].strip().lower()
        if content_type not in FLAC_TYPES | WAV_TYPES:
            raise ApiError(
                415, "unsupported_media_type", "Send the meeting as audio/flac or audio/wav."
            )
        meeting_limiter.admit(user)
        audio = await _read_body(request, settings.max_meeting_bytes)
        info = meeting_audio_info(audio, flac=content_type in FLAC_TYPES)
        if info.seconds < MIN_SECONDS:
            return MeetingResponse(segments=[], language=language, duration_seconds=info.seconds)

        reservation = meeting_limiter.reserve(user, info.seconds)
        started = time.monotonic()
        try:
            transcript = await provider.transcribe_meeting(
                audio, content_type=content_type, language=language, seconds=info.seconds
            )
        except ProviderError as error:
            if not error.may_be_billed:
                reservation.release()
            raise ApiError(
                error.status, "provider_error", error.message, retryable=error.retryable
            ) from error
        reservation.settle(transcript.seconds)
        cost = meeting_cost(transcript.seconds, info.channels)
        log.info(
            "Transcribed a %.1f-minute %s meeting (%d segments) for %s in %d ms, about $%.4f",
            transcript.seconds / 60,
            language,
            len(transcript.segments),
            user,
            (time.monotonic() - started) * 1000,
            cost or 0,
        )
        return MeetingResponse(
            segments=[
                MeetingSegment(
                    start=round(s.start, 2),
                    end=round(s.end, 2),
                    channel=s.channel,
                    speaker=s.speaker,
                    text=s.text,
                )
                for s in transcript.segments
            ],
            language=language,
            duration_seconds=round(transcript.seconds, 2),
            cost_usd=cost,
        )

    def meeting_cost(seconds: float, channels: int) -> float | None:
        """What Deepgram charges for a meeting: each channel's minutes, at the per-minute price
        (DEEPGRAM_USD_PER_MINUTE), from the length Deepgram measured. An estimate: Deepgram's
        own usage page has the exact amount."""
        if provider.name != "deepgram":
            return None
        return round(seconds / 60 * channels * settings.deepgram_usd_per_minute, 4)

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

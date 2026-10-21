"""Speech-to-text providers.

The rest of the server only knows the `SpeechProvider` interface, so another service can be
added next to Deepgram without touching the routes or the desktop app.
"""

from dataclasses import dataclass
from typing import Protocol

from ..config import Settings


@dataclass(frozen=True)
class Transcript:
    text: str


class ProviderError(Exception):
    """A provider failure, with a message meant for the person dictating."""

    def __init__(self, message: str, *, status: int, retryable: bool, may_be_billed: bool = False):
        super().__init__(message)
        self.message = message
        self.status = status
        # Safe to send the same recording again: it certainly wasn't transcribed.
        self.retryable = retryable
        # The provider may have transcribed (and billed) it anyway, e.g. after a timeout, so it
        # still counts against the daily limit.
        self.may_be_billed = may_be_billed


class SpeechProvider(Protocol):
    name: str

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        """Transcribes a WAV recording. Raises ProviderError on failure."""
        ...

    async def warmup(self) -> None:
        """Gets ready for a transcription that is about to arrive (someone started dictating),
        e.g. by opening the connection to the service. Never raises."""
        ...

    async def aclose(self) -> None: ...


def create_provider(settings: Settings) -> SpeechProvider:
    if settings.provider == "fake":
        from .fake import FakeProvider

        return FakeProvider()

    from .deepgram import DeepgramProvider

    assert settings.deepgram_api_key is not None  # noqa: S101 - checked by Settings
    return DeepgramProvider(
        api_key=settings.deepgram_api_key.get_secret_value(),
        model=settings.deepgram_model,
        base_url=settings.deepgram_base_url,
    )

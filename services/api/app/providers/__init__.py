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

    def __init__(self, message: str, *, status: int, retryable: bool):
        super().__init__(message)
        self.message = message
        self.status = status
        self.retryable = retryable


class SpeechProvider(Protocol):
    name: str

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        """Transcribes a WAV recording. Raises ProviderError on failure."""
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
    )

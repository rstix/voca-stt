"""A provider that returns fixed text, for trying the whole app without a Deepgram key.

Enable with VOCA_PROVIDER=fake. The text includes accented characters so pasting non-ASCII text
gets exercised too.
"""

from . import Transcript

_SENTENCES = {
    "en": "This is a test transcript from Voca.",
    "cs": "Zkušební přepis: příliš žluťoučký kůň úpěl ďábelské ódy.",
    "es": "Esta es una transcripción de prueba de Voca, señor.",
}


class FakeProvider:
    name = "fake"

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        sentence = _SENTENCES.get(language, _SENTENCES["en"])
        return Transcript(text=f"{sentence} ({seconds:.1f} s)")

    async def warmup(self) -> None:
        return None

    async def aclose(self) -> None:
        return None

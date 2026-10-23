"""A provider that returns fixed text, for trying the whole app without a Deepgram key.

Enable with VOCA_PROVIDER=fake. The text includes accented characters so pasting non-ASCII text
gets exercised too.
"""

from . import MeetingTranscript, Segment, Transcript

_SENTENCES = {
    "en": "This is a test transcript from Voca.",
    "cs": "Zkušební přepis: příliš žluťoučký kůň úpěl ďábelské ódy.",
    "es": "Esta es una transcripción de prueba de Voca, señor.",
}


# (channel, speaker, text): you, then two other people, on one channel like the app sends.
_MEETING = {
    "en": [
        (0, 0, "Hi, shall we start?"),
        (0, 1, "Yes. First, the release date."),
        (0, 2, "I think Friday works."),
    ],
    "cs": [
        (0, 0, "Ahoj, můžeme začít?"),
        (0, 1, "Jo. Nejdřív datum vydání."),
        (0, 2, "Pátek by měl být v pořádku, žluťoučký kůň souhlasí."),
    ],
    "es": [
        (0, 0, "Hola, ¿empezamos?"),
        (0, 1, "Sí. Primero, la fecha de lanzamiento."),
        (0, 2, "Creo que el viernes está bien, señor."),
    ],
}


class FakeProvider:
    name = "fake"

    async def transcribe(self, audio: bytes, *, language: str, seconds: float) -> Transcript:
        sentence = _SENTENCES.get(language, _SENTENCES["en"])
        return Transcript(text=f"{sentence} ({seconds:.1f} s)")

    async def transcribe_meeting(
        self, audio: bytes, *, content_type: str, language: str, seconds: float
    ) -> MeetingTranscript:
        lines = _MEETING.get(language, _MEETING["en"])
        step = max(seconds, 3.0) / len(lines)
        segments = [
            Segment(start=i * step, end=(i + 1) * step, channel=c, speaker=s, text=text)
            for i, (c, s, text) in enumerate(lines)
        ]
        return MeetingTranscript(segments=segments, seconds=seconds)

    async def warmup(self) -> None:
        return None

    async def aclose(self) -> None:
        return None

import io
import math
import struct
import wave

import pytest
from fastapi.testclient import TestClient

from app.auth import hash_token
from app.config import Settings
from app.main import create_app
from app.providers.fake import FakeProvider

TOKEN = "voca_test-token-roman"
OTHER_TOKEN = "voca_test-token-anna"


def make_wav(seconds: float, rate: int = 16_000) -> bytes:
    """A mono 16-bit WAV with a quiet 440 Hz tone."""
    frames = int(seconds * rate)
    samples = (int(3000 * math.sin(2 * math.pi * 440 * i / rate)) for i in range(frames))
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as recording:
        recording.setnchannels(1)
        recording.setsampwidth(2)
        recording.setframerate(rate)
        recording.writeframes(b"".join(struct.pack("<h", s) for s in samples))
    return buffer.getvalue()


def make_settings(**overrides) -> Settings:
    values = {
        "provider": "fake",
        "tokens": f"roman:{hash_token(TOKEN)},anna:{hash_token(OTHER_TOKEN)}",
    }
    values.update(overrides)
    # _env_file=None: never pick up a developer's local .env in tests.
    return Settings(_env_file=None, **values)


def auth(token: str = TOKEN) -> dict[str, str]:
    return {"Authorization": f"Bearer {token}"}


@pytest.fixture
def client() -> TestClient:
    with TestClient(create_app(make_settings(), FakeProvider())) as test_client:
        yield test_client

"""Server configuration, read from environment variables (and a local `.env` file).

See `.env.example` for every variable. The Deepgram key lives only here, on the server.
"""

import re
from typing import Literal, Self

from pydantic import AliasChoices, Field, SecretStr, model_validator
from pydantic_settings import BaseSettings, SettingsConfigDict

# What a person's name in VOCA_TOKENS may look like.
NAME_PATTERN = r"[A-Za-z0-9_.-]{1,40}"
_TOKEN_ENTRY = re.compile(rf"^(?P<name>{NAME_PATTERN}):(?P<hash>[0-9a-f]{{64}})$")


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_prefix="VOCA_", env_file=".env", extra="ignore")

    # "deepgram" for real transcription, "fake" for canned text (testing without a key).
    provider: Literal["deepgram", "fake"] = "deepgram"
    deepgram_api_key: SecretStr | None = Field(default=None, validation_alias="DEEPGRAM_API_KEY")
    deepgram_model: str = Field(default="nova-3", validation_alias="DEEPGRAM_MODEL")
    # https://api.eu.deepgram.com keeps audio in the EU, and is closer for people in Europe.
    deepgram_base_url: str = Field(
        default="https://api.deepgram.com", validation_alias="DEEPGRAM_BASE_URL"
    )
    # Deepgram's price per minute of audio, per channel, for showing what a meeting cost. The
    # default is what Deepgram's console shows for Nova-3 recordings ("Pre-recorded"): $0.26 an
    # hour. (Its pricing table's $0.0077 a minute is for live streaming, which Voca doesn't use.)
    deepgram_usd_per_minute: float = Field(
        default=0.26 / 60, ge=0, validation_alias="DEEPGRAM_USD_PER_MINUTE"
    )

    # Who may use the server: comma-separated "name:sha256-of-token" pairs.
    # Create entries with `uv run voca-api token <name>`.
    tokens: str = ""

    daily_limit_minutes: float = Field(default=60, gt=0)
    requests_per_minute: int = Field(default=30, gt=0)
    # Recordings are capped at 5 minutes on the desktop; 16 kHz mono 16-bit is ~9.6 MB.
    max_upload_mb: float = Field(default=15, gt=0)
    # Meeting notes are counted separately from dictation. FLAC from the app is ~1 MB a minute.
    daily_meeting_minutes: float = Field(default=240, gt=0)
    max_meeting_mb: float = Field(default=600, gt=0)

    host: str = "127.0.0.1"
    # VOCA_PORT, or PORT as set by hosts like Railway and Render.
    port: int = Field(default=8787, validation_alias=AliasChoices("VOCA_PORT", "PORT"))

    @model_validator(mode="after")
    def _check(self) -> Self:
        if self.provider == "deepgram" and not self.deepgram_api_key:
            raise ValueError(
                "DEEPGRAM_API_KEY is not set. Add it to .env, or set VOCA_PROVIDER=fake to test "
                "without Deepgram."
            )
        if not self.deepgram_base_url.startswith("https://"):
            raise ValueError(
                "DEEPGRAM_BASE_URL must start with https://, e.g. https://api.eu.deepgram.com."
            )
        self.token_hashes()  # fail at startup, not on the first request
        return self

    def token_hashes(self) -> dict[str, str]:
        """Maps sha256(token) to the user's name."""
        users: dict[str, str] = {}
        for raw in self.tokens.split(","):
            entry = raw.strip()
            if not entry:
                continue
            match = _TOKEN_ENTRY.match(entry)
            if not match:
                raise ValueError(
                    f"VOCA_TOKENS entry {entry.split(':')[0]!r} is not 'name:sha256'. "
                    "Create one with `uv run voca-api token <name>`."
                )
            users[match["hash"]] = match["name"]
        if not users:
            raise ValueError(
                "VOCA_TOKENS is empty, so nobody could use the server. "
                "Create a token with `uv run voca-api token <name>`."
            )
        return users

    @property
    def max_upload_bytes(self) -> int:
        return int(self.max_upload_mb * 1024 * 1024)

    @property
    def max_meeting_bytes(self) -> int:
        return int(self.max_meeting_mb * 1024 * 1024)

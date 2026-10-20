import sys

import pytest
from pydantic import ValidationError

from app import cli
from app.auth import TOKEN_PREFIX, TokenRegistry, hash_token, new_token
from app.config import Settings

from .conftest import TOKEN, make_settings


def test_deepgram_needs_a_key():
    with pytest.raises(ValidationError, match="DEEPGRAM_API_KEY is not set"):
        make_settings(provider="deepgram")
    settings = make_settings(provider="deepgram", DEEPGRAM_API_KEY="dg-key")
    assert settings.deepgram_api_key.get_secret_value() == "dg-key"
    assert "dg-key" not in repr(settings)


def test_tokens_must_be_configured_and_well_formed():
    with pytest.raises(ValidationError, match="VOCA_TOKENS is empty"):
        make_settings(tokens="")
    with pytest.raises(ValidationError, match="'roman' is not 'name:sha256'"):
        make_settings(tokens="roman:not-a-hash")


def test_token_entries_map_hashes_to_names():
    settings = make_settings(tokens=f" roman:{hash_token(TOKEN)} , ")
    assert settings.token_hashes() == {hash_token(TOKEN): "roman"}


def test_reads_settings_from_the_environment(monkeypatch):
    monkeypatch.setenv("VOCA_PROVIDER", "fake")
    monkeypatch.setenv("VOCA_TOKENS", f"roman:{hash_token(TOKEN)}")
    monkeypatch.setenv("VOCA_DAILY_LIMIT_MINUTES", "15")
    settings = Settings(_env_file=None)
    assert settings.daily_limit_minutes == 15
    assert settings.port == 8787


def test_new_tokens_are_random_and_recognised():
    first, second = new_token(), new_token()
    assert first != second
    assert first.startswith(TOKEN_PREFIX)
    registry = TokenRegistry({hash_token(first): "roman"})
    assert registry.user_for(first) == "roman"
    assert registry.user_for(second) is None


def test_token_command_prints_a_token_and_its_entry(monkeypatch, capsys):
    monkeypatch.setattr(sys, "argv", ["voca-api", "token", "anna"])
    cli.main()
    output = capsys.readouterr().out
    token = next(word for word in output.split() if word.startswith(TOKEN_PREFIX))
    assert f"anna:{hash_token(token)}" in output

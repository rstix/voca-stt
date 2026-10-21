import stat
import sys
from urllib.parse import parse_qs, urlsplit

import pytest
from pydantic import ValidationError

from app import cli
from app.auth import TOKEN_PREFIX, TokenRegistry, hash_token, invite_code, new_token
from app.config import Settings

from .conftest import TOKEN, make_settings


def test_deepgram_needs_a_key():
    with pytest.raises(ValidationError, match="DEEPGRAM_API_KEY is not set"):
        make_settings(provider="deepgram")
    settings = make_settings(provider="deepgram", DEEPGRAM_API_KEY="dg-key")
    assert settings.deepgram_api_key.get_secret_value() == "dg-key"
    assert "dg-key" not in repr(settings)


def test_deepgram_address_must_use_https():
    with pytest.raises(ValidationError, match="DEEPGRAM_BASE_URL must start with https"):
        make_settings(deepgram_base_url="http://api.deepgram.com")
    assert make_settings(deepgram_base_url="https://api.eu.deepgram.com").deepgram_base_url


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
    assert "voca://" not in output


def test_token_command_prints_an_invite_code_for_a_server(monkeypatch, capsys):
    monkeypatch.setattr(
        sys, "argv", ["voca-api", "token", "anna", "--server", "https://voca.example.com/"]
    )
    cli.main()
    output = capsys.readouterr().out
    invite = next(word for word in output.split() if word.startswith("voca://"))
    parts = urlsplit(invite)
    query = parse_qs(parts.query)
    assert (parts.scheme, parts.netloc) == ("voca", "connect")
    assert query["server"] == ["https://voca.example.com"]
    assert f"anna:{hash_token(query['token'][0])}" in output


def test_invite_codes_only_point_where_the_app_sends_tokens():
    assert invite_code("http://127.0.0.1:8787", "voca_x").startswith("voca://connect?")
    assert invite_code("http://localhost:8787", "voca_x")
    for address in ("http://voca.example.com", "ftp://voca.example.com", "https://"):
        with pytest.raises(ValueError):
            invite_code(address, "voca_x")


def test_token_command_refuses_a_plain_http_server(monkeypatch):
    monkeypatch.setattr(
        sys, "argv", ["voca-api", "token", "anna", "--server", "http://voca.example.com"]
    )
    with pytest.raises(SystemExit, match="https://"):
        cli.main()


def run_setup(monkeypatch, tmp_path, key: str, name: str = "roman") -> str:
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(sys, "argv", ["voca-api", "setup", name])
    monkeypatch.setattr(cli.getpass, "getpass", lambda prompt: key)
    cli.main()
    return (tmp_path / ".env").read_text()


def test_setup_creates_a_working_env_file_in_test_mode(monkeypatch, tmp_path, capsys):
    env = run_setup(monkeypatch, tmp_path, key="")
    output = capsys.readouterr().out
    token = next(word for word in output.split() if word.startswith(TOKEN_PREFIX))
    assert "VOCA_PROVIDER=fake" in env
    assert f"VOCA_TOKENS=roman:{hash_token(token)}" in env
    # The server starts with this file, and the token belongs to roman.
    settings = Settings(_env_file=tmp_path / ".env")
    assert TokenRegistry(settings.token_hashes()).user_for(token) == "roman"
    assert stat.S_IMODE((tmp_path / ".env").stat().st_mode) == 0o600


def test_setup_stores_the_deepgram_key_without_printing_it(monkeypatch, tmp_path, capsys):
    env = run_setup(monkeypatch, tmp_path, key="  dg-secret-key \n")
    assert "VOCA_PROVIDER=deepgram" in env
    assert "DEEPGRAM_API_KEY=dg-secret-key\n" in env
    assert "dg-secret" not in capsys.readouterr().out
    settings = Settings(_env_file=tmp_path / ".env")
    assert settings.deepgram_api_key.get_secret_value() == "dg-secret-key"


def test_setup_never_overwrites_an_existing_env_file(monkeypatch, tmp_path):
    (tmp_path / ".env").write_text("DEEPGRAM_API_KEY=keep-me\n")
    with pytest.raises(SystemExit, match="already exists"):
        run_setup(monkeypatch, tmp_path, key="")
    assert (tmp_path / ".env").read_text() == "DEEPGRAM_API_KEY=keep-me\n"


def test_names_cannot_break_the_token_list(monkeypatch, tmp_path):
    for name in ("ro:man", "anna,eve", "two words", "x" * 41):
        with pytest.raises(SystemExit, match="letters, digits"):
            run_setup(monkeypatch, tmp_path, key="", name=name)
    assert not (tmp_path / ".env").exists()

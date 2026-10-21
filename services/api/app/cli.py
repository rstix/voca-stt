"""`voca-api` command line.

uv run voca-api              start the server (host/port from VOCA_HOST / VOCA_PORT)
uv run voca-api setup NAME   first run: create .env with an access token for NAME
uv run voca-api token NAME   create an access token for NAME
    --server URL             also print an invite code: the address and token in one string
uv run voca-api autostart on|off|status
                             on a Mac: start the server at every login (launchd)
"""

import argparse
import getpass
import logging
import os
import re
import sys
from pathlib import Path

from pydantic import ValidationError

from .auth import hash_token, invite_code, new_token
from .config import NAME_PATTERN


def main() -> None:
    parser = argparse.ArgumentParser(prog="voca-api", description="Voca transcription server")
    commands = parser.add_subparsers(dest="command")
    commands.add_parser("serve", help="start the server (default)")
    setup = commands.add_parser("setup", help="first run: create .env with a token for you")
    setup.add_argument("name", help="your name, e.g. roman")
    token = commands.add_parser("token", help="create an access token for a person")
    token.add_argument("name", help="who the token is for, e.g. roman")
    token.add_argument(
        "--server",
        metavar="URL",
        help="the server's public address, e.g. https://voca.example.com; prints an invite code",
    )
    autostart = commands.add_parser(
        "autostart", help="on a Mac: start the server by itself at every login"
    )
    autostart.add_argument("action", choices=["on", "off", "status"])
    args = parser.parse_args()

    if args.command == "autostart":
        _autostart(args.action)
    elif args.command == "setup":
        _setup(_checked_name(args.name))
    elif args.command == "token":
        _print_token(_checked_name(args.name), args.server)
    else:
        _serve()


def _checked_name(name: str) -> str:
    # Names end up in "name:hash" entries in VOCA_TOKENS.
    if not re.fullmatch(NAME_PATTERN, name):
        sys.exit("Use up to 40 letters, digits, '.', '_' or '-' for the name, e.g. roman.")
    return name


def _setup(name: str) -> None:
    """Creates .env for running the server on this computer, with one access token. The
    Deepgram key is asked for at a hidden prompt, so it never ends up in the shell history."""
    env_file = Path(".env")
    if env_file.exists():
        sys.exit(
            f"{env_file} already exists, so nothing was changed. Edit it by hand (see "
            ".env.example), or delete it and run setup again."
        )
    key = getpass.getpass(
        "Deepgram API key (input is hidden; press Enter to start in test mode without one): "
    ).strip()
    token = new_token()
    lines = [
        "# Created by `voca-api setup`. All settings are explained in .env.example.",
        "# Never commit this file.",
        f"VOCA_PROVIDER={'deepgram' if key else 'fake'}",
        f"DEEPGRAM_API_KEY={key}",
        f"VOCA_TOKENS={name}:{hash_token(token)}",
    ]
    # Owner-only from the start: the file holds the Deepgram key.
    fd = os.open(env_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as file:
        file.write("\n".join(lines) + "\n")

    print(f"\nCreated {env_file}", "with your Deepgram key." if key else "in test mode.")
    print(
        "\nYour access token (paste it into Voca Settings → Transcription; it isn't shown again):"
    )
    print(f"\n    {token}\n")
    if not key:
        print(
            "Test mode answers every dictation with a fixed sentence. For real transcription, "
            "set DEEPGRAM_API_KEY=… and VOCA_PROVIDER=deepgram in .env, and restart the server.\n"
        )
    print("Start the server with:  uv run voca-api")


def _print_token(name: str, server: str | None = None) -> None:
    token = new_token()
    invite = None
    if server is not None:
        try:
            invite = invite_code(server, token)
        except ValueError as error:
            sys.exit(str(error))
    print(f"Access token for {name} (paste it into Voca Settings; it isn't stored anywhere):\n")
    print(f"    {token}\n")
    if invite:
        print(f"Or send {name} this invite code, which also holds the server address. Send it")
        print("privately (it works like a password); it's pasted into the same field in Voca:\n")
        print(f"    {invite}\n")
    print("Add this entry to VOCA_TOKENS (separate several people with commas):\n")
    print(f"    {name}:{hash_token(token)}\n")


def _autostart(action: str) -> None:
    if sys.platform != "darwin":
        sys.exit("Autostart uses launchd, so it only works on a Mac.")
    from . import autostart
    from .config import Settings

    try:
        port = Settings().port
    except ValidationError:
        port = 8787  # .env has a problem; the server's log will say which
    url = f"http://127.0.0.1:{port}"
    plist, log = autostart.default_plist_path(), autostart.default_log_path()
    try:
        if action == "on":
            # The voca-api command next to this Python, in services/api/.venv.
            script = Path(sys.executable).parent / "voca-api"
            print(
                autostart.enable(script=script, workdir=Path.cwd(), url=url, plist=plist, log=log)
            )
        elif action == "off":
            print(autostart.disable(plist=plist))
        else:
            print(autostart.status(url=url, plist=plist, log=log))
    except RuntimeError as error:
        sys.exit(str(error))


def _serve() -> None:
    import uvicorn

    from .config import Settings
    from .main import create_app

    logging.basicConfig(
        level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s"
    )
    try:
        settings = Settings()
    except ValidationError as error:
        problems = "\n".join(
            f"  - {issue['msg'].removeprefix('Value error, ')}" for issue in error.errors()
        )
        sys.exit(f"Voca API can't start; fix .env first:\n{problems}")
    uvicorn.run(create_app(settings), host=settings.host, port=settings.port)

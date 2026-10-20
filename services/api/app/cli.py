"""`voca-api` command line.

uv run voca-api              start the server (host/port from VOCA_HOST / VOCA_PORT)
uv run voca-api token NAME   create an access token for NAME
"""

import argparse
import logging
import sys

from pydantic import ValidationError

from .auth import hash_token, new_token


def main() -> None:
    parser = argparse.ArgumentParser(prog="voca-api", description="Voca transcription server")
    commands = parser.add_subparsers(dest="command")
    commands.add_parser("serve", help="start the server (default)")
    token = commands.add_parser("token", help="create an access token for a person")
    token.add_argument("name", help="who the token is for, e.g. roman")
    args = parser.parse_args()

    if args.command == "token":
        _print_token(args.name)
    else:
        _serve()


def _print_token(name: str) -> None:
    token = new_token()
    print(f"Access token for {name} (paste it into Voca Settings; it isn't stored anywhere):\n")
    print(f"    {token}\n")
    print("Add this entry to VOCA_TOKENS in .env (separate several people with commas):\n")
    print(f"    {name}:{hash_token(token)}\n")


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

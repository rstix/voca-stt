"""Starts the server automatically on a Mac, with launchd (`voca-api autostart on`).

A LaunchAgent runs this checkout's `voca-api` in services/api (so it reads .env there) at every
login, and starts it again if it stops. Its output goes to ~/Library/Logs/voca-api.log.

The functions take their paths and the `launchctl` runner as arguments, so the tests can run
them anywhere.
"""

import os
import plistlib
import subprocess
import time
import urllib.request
from collections.abc import Callable
from pathlib import Path

LABEL = "com.vocastt.api"

Runner = Callable[[list[str]], subprocess.CompletedProcess]


def default_plist_path() -> Path:
    return Path.home() / "Library" / "LaunchAgents" / f"{LABEL}.plist"


def default_log_path() -> Path:
    return Path.home() / "Library" / "Logs" / "voca-api.log"


def launchctl(args: list[str]) -> subprocess.CompletedProcess:
    return subprocess.run(["/bin/launchctl", *args], capture_output=True, text=True)  # noqa: S603


def agent(*, script: Path, workdir: Path, log: Path) -> dict:
    """The LaunchAgent definition."""
    return {
        "Label": LABEL,
        "ProgramArguments": [str(script)],
        "WorkingDirectory": str(workdir),
        "RunAtLoad": True,
        # Start it again if it stops (a crash, or a broken .env after an edit).
        "KeepAlive": True,
        "ThrottleInterval": 30,
        "StandardOutPath": str(log),
        "StandardErrorPath": str(log),
        "EnvironmentVariables": {"PYTHONUNBUFFERED": "1"},
    }


def protected_folder_warning(workdir: Path, home: Path) -> str:
    """macOS guards Documents, Desktop and Downloads against background programs. A server
    started from there may be refused access (or macOS asks first)."""
    for name in ("Documents", "Desktop", "Downloads"):
        if workdir.is_relative_to(home / name):
            return (
                f"\nNote: this folder is in ~/{name}, which macOS protects from background "
                "programs. If the server doesn't start (the log says \"Operation not "
                'permitted"), allow the access when macOS asks, or move the repository '
                "elsewhere (e.g. ~/Developer) and run this again."
            )
    return ""


def server_answers(url: str, timeout: float = 1.0) -> bool:
    """Whether a Voca server answers at `url` (e.g. one started in a Terminal)."""
    # No proxy: macOS proxy settings could otherwise send this local check elsewhere.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(f"{url}/health", timeout=timeout) as response:
            return response.status == 200
    except OSError:
        return False


def enable(
    *,
    script: Path,
    workdir: Path,
    url: str,
    plist: Path,
    log: Path,
    run: Runner = launchctl,
    answers: Callable[[str], bool] = server_answers,
    wait_seconds: float = 10.0,
    home: Path | None = None,
) -> str:
    """Installs and starts the agent. Returns what to tell the person; raises RuntimeError with
    the reason when it can't."""
    if not (workdir / ".env").exists():
        raise RuntimeError(
            "There's no .env here. Run this in services/api after `uv run voca-api setup`."
        )
    domain = f"gui/{os.getuid()}"
    # Restarting an agent that's already installed (e.g. to pick up new code) is fine; another
    # server on the same port is not, because the agent would keep failing to start.
    installed = run(["print", f"{domain}/{LABEL}"]).returncode == 0
    if installed:
        run(["bootout", f"{domain}/{LABEL}"])
        time.sleep(1)
    elif answers(url):
        raise RuntimeError(
            f"A Voca server is already running at {url}, probably in a Terminal window. "
            "Stop it with Ctrl+C, then run this again."
        )

    plist.parent.mkdir(parents=True, exist_ok=True)
    log.parent.mkdir(parents=True, exist_ok=True)
    plist.write_bytes(plistlib.dumps(agent(script=script, workdir=workdir, log=log)))
    result = run(["bootstrap", domain, str(plist)])
    if result.returncode != 0:
        raise RuntimeError(f"launchctl couldn't start it: {result.stderr.strip()}")

    warning = protected_folder_warning(workdir, home or Path.home())
    deadline = time.monotonic() + wait_seconds
    while time.monotonic() < deadline:
        if answers(url):
            return (
                f"The Voca server is running at {url} and will start by itself at every login.\n"
                f"Log: {log}\n"
                "After updating the code, run `uv run voca-api autostart on` again to restart it."
                + warning
            )
        time.sleep(0.5)
    return (
        f"Autostart is set up, but the server didn't answer at {url} yet. "
        f"Check the log for the reason: {log}" + warning
    )


def disable(*, plist: Path, run: Runner = launchctl) -> str:
    run(["bootout", f"gui/{os.getuid()}/{LABEL}"])
    if plist.exists():
        plist.unlink()
        return (
            "Autostart is off, and the server has stopped. Start it by hand with `uv run voca-api`."
        )
    return "Autostart was not set up."


def status(
    *, url: str, plist: Path, log: Path, answers: Callable[[str], bool] = server_answers
) -> str:
    installed = "on" if plist.exists() else "off"
    running = "answering" if answers(url) else "not answering"
    return f"Autostart is {installed}. The server at {url} is {running}.\nLog: {log}"

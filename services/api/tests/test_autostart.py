import plistlib
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import pytest

from app import autostart, cli

URL = "http://127.0.0.1:8787"


class FakeLaunchctl:
    """Records launchctl calls. `installed` says whether the agent is already loaded."""

    def __init__(self, installed: bool = False, fail_bootstrap: bool = False):
        self.installed = installed
        self.fail_bootstrap = fail_bootstrap
        self.calls: list[list[str]] = []

    def __call__(self, args: list[str]) -> subprocess.CompletedProcess:
        self.calls.append(args)
        failed = (args[0] == "print" and not self.installed) or (
            args[0] == "bootstrap" and self.fail_bootstrap
        )
        return subprocess.CompletedProcess(args, 1 if failed else 0, "", "boom" if failed else "")


def setup_dir(tmp_path: Path) -> dict:
    workdir = tmp_path / "services-api"
    workdir.mkdir()
    (workdir / ".env").write_text("VOCA_PROVIDER=fake\n")
    return {
        "script": workdir / ".venv" / "bin" / "voca-api",
        "workdir": workdir,
        "url": URL,
        "plist": tmp_path / "LaunchAgents" / "com.vocastt.api.plist",
        "log": tmp_path / "Logs" / "voca-api.log",
        "wait_seconds": 0.2,
    }


def test_on_installs_an_agent_that_runs_this_server(tmp_path, monkeypatch):
    monkeypatch.setattr(autostart.time, "sleep", lambda seconds: None)
    paths = setup_dir(tmp_path)
    run = FakeLaunchctl()
    answers = iter([False, True])  # nothing running yet; then the new server answers

    message = autostart.enable(**paths, run=run, answers=lambda url: next(answers))

    agent = plistlib.loads(paths["plist"].read_bytes())
    assert agent["Label"] == "com.vocastt.api"
    assert agent["ProgramArguments"] == [str(paths["script"])]
    assert agent["WorkingDirectory"] == str(paths["workdir"])  # where .env is
    assert agent["RunAtLoad"] is True and agent["KeepAlive"] is True
    assert agent["StandardErrorPath"] == str(paths["log"])
    assert run.calls[-1][:1] == ["bootstrap"]
    assert run.calls[-1][2] == str(paths["plist"])
    assert "running at http://127.0.0.1:8787" in message


def test_on_restarts_an_agent_that_is_already_installed(tmp_path, monkeypatch):
    monkeypatch.setattr(autostart.time, "sleep", lambda seconds: None)
    run = FakeLaunchctl(installed=True)
    autostart.enable(**setup_dir(tmp_path), run=run, answers=lambda url: True)
    assert [call[0] for call in run.calls] == ["print", "bootout", "bootstrap"]


def test_on_refuses_while_another_server_is_running(tmp_path):
    paths = setup_dir(tmp_path)
    run = FakeLaunchctl()
    with pytest.raises(RuntimeError, match="already running"):
        autostart.enable(**paths, run=run, answers=lambda url: True)
    assert not paths["plist"].exists()
    assert [call[0] for call in run.calls] == ["print"]


def test_on_needs_the_env_file(tmp_path):
    paths = setup_dir(tmp_path)
    (paths["workdir"] / ".env").unlink()
    with pytest.raises(RuntimeError, match="no .env"):
        autostart.enable(**paths, run=FakeLaunchctl(), answers=lambda url: False)


def test_on_points_to_the_log_when_the_server_does_not_answer(tmp_path, monkeypatch):
    monkeypatch.setattr(autostart.time, "sleep", lambda seconds: None)
    paths = setup_dir(tmp_path)
    message = autostart.enable(**paths, run=FakeLaunchctl(), answers=lambda url: False)
    assert "didn't answer" in message
    assert str(paths["log"]) in message


def test_warns_about_folders_macos_protects(tmp_path, monkeypatch):
    monkeypatch.setattr(autostart.time, "sleep", lambda seconds: None)
    paths = setup_dir(tmp_path)
    home = tmp_path.parent
    answers = iter([False, True])
    message = autostart.enable(
        **paths, run=FakeLaunchctl(), answers=lambda url: next(answers), home=home
    )
    assert "Operation not permitted" not in message

    documents = tmp_path / "home" / "Documents" / "voca-stt"
    documents.mkdir(parents=True)
    assert "~/Documents" in autostart.protected_folder_warning(documents, tmp_path / "home")
    assert (
        autostart.protected_folder_warning(tmp_path / "home" / "Developer", tmp_path / "home") == ""
    )


def test_on_reports_a_launchctl_failure(tmp_path):
    paths = setup_dir(tmp_path)
    with pytest.raises(RuntimeError, match="boom"):
        autostart.enable(**paths, run=FakeLaunchctl(fail_bootstrap=True), answers=lambda url: False)


def test_off_stops_and_removes_the_agent(tmp_path):
    paths = setup_dir(tmp_path)
    paths["plist"].parent.mkdir(parents=True)
    paths["plist"].write_bytes(b"x")
    run = FakeLaunchctl(installed=True)
    assert "off" in autostart.disable(plist=paths["plist"], run=run)
    assert not paths["plist"].exists()
    assert run.calls[0][0] == "bootout"
    assert "was not set up" in autostart.disable(plist=paths["plist"], run=run)


def test_status_says_whether_it_is_on_and_answering(tmp_path):
    paths = setup_dir(tmp_path)
    text = autostart.status(
        url=URL, plist=paths["plist"], log=paths["log"], answers=lambda url: False
    )
    assert "Autostart is off" in text and "not answering" in text


def test_the_health_check_reaches_a_local_server():
    class Health(BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(200 if self.path == "/health" else 404)
            self.end_headers()

        def log_message(self, *args):
            pass

    server = HTTPServer(("127.0.0.1", 0), Health)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        assert autostart.server_answers(f"http://127.0.0.1:{server.server_port}") is True
    finally:
        server.shutdown()
    assert autostart.server_answers("http://127.0.0.1:9", timeout=0.2) is False


def test_the_command_is_for_macs_only(monkeypatch):
    monkeypatch.setattr(sys, "platform", "linux")
    monkeypatch.setattr(sys, "argv", ["voca-api", "autostart", "on"])
    with pytest.raises(SystemExit, match="only works on a Mac"):
        cli.main()

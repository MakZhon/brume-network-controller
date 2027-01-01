"""Unprivileged end-to-end checks on the fixed lab source, using loopback only."""
from http.client import HTTPConnection
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def launch(binary, directory):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    env = dict(BNC_LISTEN=f"127.0.0.1:{port}", BNC_MODE="probe-live",
               BNC_PROBE_SOURCE="fixture")
    child = subprocess.Popen([binary], cwd=directory, env=env,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    return child, port


def until(check):
    end = time.monotonic() + 5
    while time.monotonic() < end:
        if check():
            return
        time.sleep(.02)
    raise AssertionError("lab deadline")


def safe(data):
    marker = b"PRIVATE-PROBE-CHECK"
    assert marker not in data and marker.hex().encode() not in data.lower()


def exercise(binary, root):
    token = root / "probe-fixture/token"
    child, port = launch(binary, root)
    try:
        until(lambda: token.exists() and token.stat().st_size == 64)
        secret = token.read_bytes()
        duplicate, _ = launch(binary, root)
        try:
            logs = b"".join(duplicate.communicate(timeout=4))
            assert duplicate.returncode != 0 and token.read_bytes() == secret
            assert secret not in logs
        finally:
            if duplicate.poll() is None:
                duplicate.kill()
                duplicate.wait()
        host = f"127.0.0.1:{port}"
        headers = {"Origin": f"http://{host}", "Authorization": "Bearer " + secret.decode(),
                   "Content-Type": "application/json"}

        def post(op, status=200, tab="1"*32, **fields):
            client = HTTPConnection("127.0.0.1", port, timeout=4)
            try:
                body = json.dumps(dict(tab=tab, **fields))
                client.request("POST", "/api/v1/probe/" + op, body, headers)
                response = client.getresponse()
                raw = response.read()
                safe(raw)
                assert response.status == status and response.getheader("Cache-Control") == "no-store"
                return json.loads(raw) if status == 200 else None
            finally:
                client.close()

        assert post("capabilities")["fixture"]
        start = dict(slot="A", clients=["192.0.2.15"], seconds=60, request="2"*32,
                     replace=False, revision=0)
        assert post("start", **start)["revision"] == 1
        until(lambda: post("status", revision=1)["quality"]["packets_in"] >= 6)
        post("stop", revision=1, discard=False)
        until(lambda: post("status", revision=1)["pending"])
        report = post("result", revision=1, pending=True, slot="A")
        assert report["summary"]["observed"] == 2
        receipt = post("decide", revision=1, save=True)
        assert receipt["revision"] == 2 and not receipt["pending"]
        assert post("decide", revision=1, save=True) == receipt
        post("decide", 409, revision=1, save=False)
        post("decide", 410, tab="3"*32, revision=1, save=True)
        post("clear", 410, tab="3"*32, revision=1, transition="save")
        post("clear", 409, revision=1, transition="discard")
        post("result", 410, tab="3"*32, revision=2, pending=False, slot="A")
        start.update(request="4"*32, revision=2)
        post("start", 409, **start)
        start.update(replace=True)
        post("start", **start)
        post("decide", 409, revision=1, save=True)
        post("clear", 409, revision=1, transition="save")
        until(lambda: post("status", revision=3)["phase"] == "running")
        post("stop", revision=3, discard=True)
        until(lambda: post("status", revision=3)["phase"] == "ready")
        assert post("result", revision=3, pending=False, slot="A") == report
        start.update(request="5"*32, revision=3)
        post("start", **start)
        until(lambda: post("status", revision=4)["phase"] == "running")
        assert not (root / "local").exists()
    finally:
        child.terminate()
        try:
            logs = b"".join(child.communicate(timeout=4))
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise
    safe(logs)
    assert child.returncode == 0 and not token.exists() and secret not in logs
    assert not list((root / "probe-fixture").iterdir())


if __name__ == "__main__":
    if not __debug__:
        sys.exit("Enable assertions")
    with tempfile.TemporaryDirectory() as work:
        exercise(Path(sys.argv[1]).resolve(strict=True), Path(work))
    print("OK: lock, ownership, privacy, cancellation, replacement guard, SIGTERM")

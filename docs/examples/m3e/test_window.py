"""Local fault injection. Run as an ordinary user. Never executes the original file."""
import os
import signal
import subprocess
import tempfile
import time
from pathlib import Path

SOURCE = Path(__file__).with_name("window.sh").read_text()
OPEN = ["open-180s", "owner-checked-routing"]
if os.geteuid() == 0 or not __debug__:
    raise SystemExit("Use an unprivileged user and enable Python assertions")


def until(predicate):
    deadline = time.monotonic() + 6
    while not predicate():
        if time.monotonic() > deadline:
            raise AssertionError("keeper did not reach expected state")
        time.sleep(0.01)


def fixture(root):
    script = SOURCE
    for real, fake in [
        ("/usr/sbin/iptables", "ipt"),
        ("/tmp/sysinfo/model", "model"),
        ("/etc/openwrt_release", "release"),
        ("/proc/net/netfilter/nfnetlink_queue", "queue"),
        ("/tmp/bnc-m3e-window.lock", "lock"),
        ("PATH=/usr/sbin:/usr/bin:/sbin:/bin", "PATH=$PWD:/usr/bin:/bin"),
        ('[ "$n" -lt 180 ]', '[ "$n" -lt 20 ]'),
    ]:
        assert real in script
        script = script.replace(real, fake)
    assert "/usr/sbin/" not in script and "ipt=ipt\nsave=ipt-save\n" in script
    (root / "copy.sh").write_text(script)
    (root / "release").touch()
    (root / "queue").write_text("200 14907 0 2 65531 0 0 1 1\n")
    (root / "model").write_text("GL.iNet GL-MT5000\n")
    mocks = {
        "id": "echo 0",
        "ip": "echo default dev eth1",
        "sleep": "exec /bin/sleep 0.05",
        "ipt-save": """
echo '*mangle'
for p in tcp udp; do
    echo "[0:0] -A FORWARD -i br-lan -o eth1 -p $p -j NFQUEUE --queue-num 200"
    if [ -f "$p" ]; then cat "$p"; fi
done
echo COMMIT""",
        "ipt": """
if [ "$1" = --version ]; then echo 'iptables v1.8.7 (legacy)'; exit; fi
shift 4
op=$1
p=$6
shift
[ "$1" = OUTPUT ] || exit 2
case "$p" in tcp|udp) ;; *) exit 2 ;; esac
echo "$op $p" >> log
case "$op" in
    -A)
        echo "$*" > "$p"
        if [ "$p" = tcp ] && [ -f stall ]; then
            touch appended
            /bin/sleep 0.4
        fi
        if [ -f "kill-$p" ]; then kill -KILL "$$"; fi
        if [ -f "error-$p" ]; then exit 1; fi
        ;;
    -C) [ -f "$p" ] && [ "$(cat "$p")" = "$*" ] ;;
    -D)
        if [ -f persistent ]; then exit 1; fi
        if [ -f retry ]; then rm retry; exit 1; fi
        [ "$(cat "$p")" = "$*" ] && rm "$p"
        ;;
    *) exit 2 ;;
esac""",
    }
    for name, body in mocks.items():
        file = root / name
        file.write_text("#!/bin/sh\n" + body + "\n")
        file.chmod(0o700)


with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    fixture(root)

    def start(args):
        return subprocess.Popen(
            ["/bin/sh", "copy.sh", *args], cwd=root, start_new_session=True,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env={"LC_ALL": "C"}
        )

    def clean():
        return not any((root / name).exists() for name in ("tcp", "udp", "lock"))

    assert start([]).wait(6) == 0
    assert start(OPEN[:1]).wait(6) != 0 and not (root / "log").exists()
    for name in ("error-tcp", "error-udp", "kill-tcp", "kill-udp", "retry"):
        flag = root / name
        flag.touch()
        assert (start(OPEN).wait(6) == 0) == (name == "retry")
        assert clean()
        flag.unlink(missing_ok=True)

    (root / "stall").touch()
    proc = start(OPEN)
    until((root / "appended").exists)
    proc.kill()
    assert proc.wait(6) == -signal.SIGKILL
    until(clean)
    (root / "stall").unlink()

    proc = start(OPEN)
    until(lambda: any((root / "lock").glob("ready.*")))
    assert start(OPEN).wait(6) != 0 and (root / "udp").exists()
    os.killpg(proc.pid, signal.SIGHUP)
    assert proc.wait(6) != 0
    until(clean)

    (root / "persistent").touch()
    assert start(OPEN).wait(6) != 0 and (root / "lock").is_dir()
    assert start(OPEN).wait(6) != 0
    (root / "persistent").unlink()
    (root / "lock").rmdir()
    assert start(["remove-orphans"]).wait(6) == 0 and clean()
    (root / "tcp").write_text("unrelated bnc-m3e-tcp rule")
    assert start(OPEN).wait(6) != 0
    assert start(["remove-orphans"]).wait(6) != 0 and (root / "tcp").exists()
    print("OK: read-only, failed appends, retry, SIGKILL, lock, SIGHUP, manual recovery")

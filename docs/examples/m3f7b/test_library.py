"""Offline HTTP acceptance, using only our own loopback listener and temporary stand."""
import concurrent.futures
import contextlib
import copy
import http.client
import json
from pathlib import Path
import select
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[3]
BIN = ROOT / "controller/target/debug/brume-controller"
BASE = "/api/v1/management/"
TCP = "youtube-video-tcp"
QUIC = "youtube-video-quic"


def model(name="plain"):
    doc = json.loads((ROOT / f"docs/examples/m3f7a/{name}.json").read_text())
    s = doc["strategy"]
    del s["id"], s["revision"]
    return s


def edit(state):
    return dict(expected_generation=state["catalog_generation"],
                catalog=copy.deepcopy(state["catalog"]),
                component_names=copy.deepcopy(state["component_names"]))


def rule(state, key=TCP):
    return next(r for r in state["catalog"]["bindings"] if r["id"] == key)


def assignments(state):
    return {r["binding_id"]: r["assignment"] for r in state["rules"]}


class Library(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.db = self.work / "local/m3f7/library.sqlite3"
        self.proc = None
        self.addCleanup(self.stop)
        self.start()

    def start(self, mode="manage-local"):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]
        self.host = f"127.0.0.1:{self.port}"
        self.proc = subprocess.Popen([BIN], cwd=self.work, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                     env=dict(BNC_MODE=mode, BNC_LISTEN=self.host))
        # The child logs this address only after bind and initialization. Never
        # probe an arbitrary occupied port or use a previous process's token.
        self.assertTrue(select.select([self.proc.stdout], [], [], 8)[0])
        self.assertIn(self.host.encode(), self.proc.stdout.readline(4096))
        if mode == "manage-local":
            token = (self.work / "local/m3c/token").read_text().strip()
            self.assertTrue(token and token != getattr(self, "token", None))
            self.token = token

    def stop(self):
        p = self.proc
        if p is None:
            return
        # A detached M3C expiry helper normally notices the decision within
        # one second. Keep the parent alive to reap it, also on assertions.
        deadline = time.monotonic() + 2
        while p.poll() is None and time.monotonic() < deadline:
            children = Path(f"/proc/{p.pid}/task").glob("*/children")
            try:
                if not any(path.read_text().strip() for path in children):
                    break
            except FileNotFoundError:
                break
            time.sleep(0.05)
        if p.poll() is None:
            p.terminate()
        try:
            p.wait(timeout=7)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait(timeout=4)
        p.stdout.close()
        self.proc = None

    def restart(self):
        self.stop()
        self.start()

    def request(self, op, data=None, status=200, headers=None, duplicate=None,
                management=False, method=None, store=True):
        self.assertIsNone(self.proc.poll())
        path = BASE + ("" if management else "library/") + op
        h = {"Authorization": "Bearer " + self.token, "Host": self.host,
             "Origin": "http://" + self.host, "Content-Type": "application/json"}
        h.update(headers or {})
        body = b"" if data is None else data if isinstance(data, bytes) else json.dumps(data).encode()
        with contextlib.closing(http.client.HTTPConnection("127.0.0.1", self.port, timeout=8)) as c:
            c.putrequest(method or ("GET" if data is None else "POST"), path, skip_host=True)
            for k, v in h.items():
                if v is not None:
                    c.putheader(k, v)
                    if duplicate == k:
                        c.putheader(k, v)
            c.putheader("Content-Length", str(len(body)))
            c.endheaders(body)
            resp = c.getresponse()
            raw = resp.read(2 * 1024 * 1024 + 1)
            self.assertLessEqual(len(raw), 2 * 1024 * 1024)
            self.assertNotIn(self.token.encode(), raw)
            if store:
                self.assertEqual(resp.getheader("Cache-Control"), "no-store")
            if status is None:
                return resp.status
            self.assertEqual(resp.status, status, op + " " + str(resp.status))
            result = json.loads(raw)
            if store and not management:
                if status == 200:
                    self.assertIs(result["tested"], False)
                    self.assertEqual(result["trial_status"], "untested")
                else:
                    self.assertTrue(result["code"] and result["message"])
            return result

    def state(self):
        return self.request("state")

    def copy(self):
        return self.request("copy", dict(strategy_id="split", revision=1))["strategy_id"]

    def test_acceptance_restart(self):
        start = self.state()
        self.assertEqual(len(start["rules"]), 5)
        self.assertEqual(len(self.request("list", {})["items"]), 6)
        sid = self.copy()
        v1 = dict(strategy_id=sid, revision=1)
        original = self.request("get", v1)["strategy"]
        a = dict(**v1, binding_id=TCP, expected_generation=1)
        warning = self.request("assess", a)["assignment"]
        self.assertEqual(warning["status"], "needs_review")
        self.assertEqual(self.request("assign", a, 409)["assignment"], warning)
        self.request("assign", dict(**a, accept_needs_review=True))
        new = copy.deepcopy(original)
        del new["id"], new["revision"]
        new["name"] = "Правка"
        new["steps"][0]["arguments"][0]["value"][0]["offset"] = -2
        rev = dict(strategy_id=sid, strategy=new, expected_revision=1)
        self.assertEqual(self.request("revise", rev)["revision"], 2)
        rev["expected_revision"] = 2
        self.assertFalse(self.request("revise", json.dumps(rev, sort_keys=True, indent=2).encode())["changed"])
        self.proc.kill()
        self.restart()
        self.assertEqual(self.request("get", v1)["strategy"], original)
        self.assertEqual(self.request("get", dict(strategy_id=sid, revision=2))["strategy"],
                         dict(new, id=sid, revision=2))
        now = self.state()
        self.assertEqual(now["catalog_generation"], 2)
        self.assertEqual(assignments(now)[TCP], warning)
        for key in assignments(start).keys() - {TCP}:
            self.assertEqual(assignments(start)[key], assignments(now)[key])
        history = self.request("history", dict(strategy_id=sid, limit=1))
        self.assertEqual(history["next_offset"], 1)
        self.assertEqual(history["items"][0]["revision"], 2)
        self.assertEqual(history["items"][0]["total_references"], 1)
        for generation, revision in [(2, 2), (3, 1)]:
            result = self.request("assign", dict(a, expected_generation=generation,
                                                 revision=revision, accept_needs_review=True))
            self.assertEqual(result["assignment"]["revision"], revision)
        self.request("unassign", dict(binding_id=TCP, expected_generation=4))
        self.request("delete", dict(strategy_id=sid, expected_revision=2))
        self.restart()
        self.assertIsNone(assignments(self.state())[TCP])
        self.request("get", v1, 404)
        self.assertNotEqual(sid, self.copy())

    def test_round_trip(self):
        s = model()
        s["steps"][0]["arguments"][0]["value"] = [-1, {"marker": "host", "offset": 0}, -1]
        s["steps"][1]["group_arguments"] = [
            dict(group="payload", arguments=[dict(key="payload", value=["http_req"])])]
        s["steps"].append(dict(id="urgent", method="oob", arguments=[
            dict(key="urp", value=dict(position=dict(marker="host", offset=0)))]))
        data = dict(strategy=s)
        self.request("validate", data)
        sid = self.request("create", data)["strategy_id"]
        self.restart()
        self.assertEqual(self.request("get", dict(strategy_id=sid, revision=1))["strategy"],
                         dict(s, id=sid, revision=1))
        raw = json.dumps(data)
        for body in [raw.replace('"name":', r'"\u006eame":"x","name":'),
                     raw.replace('"key":', r'"k\u0065y":"x","key":', 1),
                     raw.replace('"steps": [', '"steps": [{"id":"x","unknown":1},')]:
            self.assertIn(self.request("create", body.encode(), None), [400, 422])
        huge = raw.replace('"id": "first"', '"id":' + " " * 16384 + '"first"')
        self.assertEqual(self.request("create", huge.encode(), 422)["step_number"], 1)
        for key in ["source", "tested", "generation", "compatibility", "revision", "id"]:
            self.request("create", dict(data, **{key: "builtin"}), 400)
        self.request("create", dict(strategy=dict(s, id="split")), 400)
        self.request("create", dict(strategy=dict(s, name="я" * 65)), 422)
        self.request("revise", dict(strategy_id="split", expected_revision=1, strategy=s), 409)
        self.request("delete", dict(strategy_id="split", expected_revision=1), 409)

    def test_resources(self):
        for kind in ["chain", "chain", "external"]:
            s = model(kind)
            sid = self.request("create", dict(strategy=s))["strategy_id"]
            v = self.request("get", dict(strategy_id=sid, revision=1))
            self.assertEqual(v["strategy"], dict(s, id=sid, revision=1))
            resource, = v["resources"]
            self.assertEqual(len(resource["consumers"]), 1)
            self.assertEqual(resource["source"], "step" if kind == "chain" else "external")
            self.assertEqual(bool(resource["producer"]), kind == "chain")
        chain = model("chain")
        self.request("validate", dict(strategy=chain))
        chain["steps"].reverse()
        self.assertEqual(self.request("create", dict(strategy=chain), 422)["step_number"], 1)
        chain["steps"][0]["inputs"][0]["source"] = "file"
        self.request("create", dict(strategy=chain), 422)

    def test_r1_and_stale_confirmation(self):
        a = dict(binding_id=TCP, strategy_id=self.copy(), revision=1, expected_generation=1)
        self.request("assign", a, 409)
        change = edit(self.state())
        rule(change)["filter"]["protocol"] = "tls"
        self.request("catalog", change)
        self.request("assign", dict(a, accept_needs_review=True), 409)
        s = model()
        s["steps"] = [dict(id="http", method="multisplit", arguments=[],
                           group_arguments=[dict(group="payload", arguments=[
                               dict(key="payload", value=["http_req"])])])]
        sid = self.request("create", dict(strategy=s))["strategy_id"]
        a.update(expected_generation=2, strategy_id=sid)
        self.assertEqual(self.request("assess", a)["assignment"]["reason"], "no_applicable_step")
        for key in [TCP, QUIC]:
            self.request("assign", dict(a, binding_id=key, accept_needs_review=True), 422)
        s.update(transport="udp", steps=[dict(id="udp", method="udplen", arguments=[],
                                            group_arguments=[dict(group="payload", arguments=[
                                                dict(key="payload", value=["dht"])])])])
        a.update(binding_id=QUIC, strategy_id=self.request("create", dict(strategy=s))["strategy_id"])
        self.assertEqual(self.request("assess", a)["assignment"]["reason"], "no_applicable_step")
        self.request("assign", dict(a, accept_needs_review=True), 422)
        self.assertEqual(self.state()["catalog_generation"], 2)

    def test_catalog(self):
        sid = self.copy()
        self.request("assign", dict(binding_id=TCP, strategy_id=sid, revision=1,
                                    expected_generation=1, accept_needs_review=True))
        before = self.state()
        change = edit(before)
        change["catalog"]["services"][0]["name"] = "Переименование"
        change["component_names"][0]["name"] = "Сайт 2"
        self.request("catalog", change)
        self.assertEqual(assignments(before), assignments(self.state()))
        draft = self.request("draft", dict(catalog=json.dumps(self.state()["catalog"]), copies=[]),
                             management=True)
        self.assertEqual([row["fields"] for row in draft["diff"]["changes"]], [["service_name"]] * 3)
        for scenario in ["remove", "move", "shared", "filter"]:
            change = edit(self.state())
            b = rule(change)
            if scenario == "remove":
                change["catalog"]["bindings"].remove(b)
            elif scenario == "move":
                b.update(component_id="web", priority=99)
            elif scenario == "shared":
                change["catalog"]["domain_lists"][0]["domains"].append("demo.example")
            else:
                b["filter"]["protocol"] = "http"
            self.assertTrue(self.request("catalog", change, 409)["usage"])
        change = edit(self.state())
        change["catalog"]["strategies"][0]["copy_id"] = "absent"
        self.request("catalog", change, 422)
        change = edit(self.state())
        rule(change)["enabled"] = False
        self.request("catalog", change)
        usage = self.request("delete", dict(strategy_id=sid, expected_revision=1), 409)["usage"]
        self.assertEqual(usage, [dict(binding_id=TCP, revision=1, enabled=False)])
        change = edit(self.state())
        rule(change)["enabled"] = True
        self.request("catalog", change)
        for key, gen in [(TCP, 5), (QUIC, 6)]:
            self.request("unassign", dict(binding_id=key, expected_generation=gen))
        change = edit(self.state())
        c = change["catalog"]
        c["domain_lists"][0]["domains"].append({"exact": "demo.example"})
        c["bindings"].reverse()
        rule(change)["exclude"] = {"domains": ["skip.example"]}
        c["services"][0]["components"][1] = dict(id="video", selectors=[dict(domain_list_ids=["youtube-video"])])
        self.request("catalog", change)
        self.restart()
        self.assertEqual(self.state()["catalog"], c)
        self.assertEqual(self.state()["component_names"], change["component_names"])
        self.request("draft", dict(catalog=json.dumps(before["catalog"]), copies=[]), management=True)
        self.assertEqual(self.state()["catalog"], c)

    def test_separate_namespaces(self):
        change = edit(self.state())
        original = assignments(self.state())[TCP]
        legacy = next(s for s in change["catalog"]["strategies"] if s["id"] == "video-tcp")
        legacy["id"] = original["strategy_id"]
        rule(change)["strategy_id"] = legacy["id"]
        self.request("catalog", change)
        self.restart()
        row = next(r for r in self.state()["rules"] if r["binding_id"] == TCP)
        self.assertEqual(row["legacy_ref"], legacy)
        self.assertEqual(row["assignment"], original)
        self.assertNotIn("group", original)
        self.assertNotIn("copy_id", original)

    def race(self, *actions):
        barrier = threading.Barrier(2, timeout=4)

        def run(action):
            barrier.wait()
            return self.request(*action, status=None)

        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            return sorted(pool.map(run, actions))

    def test_competing_tabs(self):
        sid = self.copy()
        updates = [("revise", dict(strategy_id=sid, expected_revision=1,
                                   strategy=dict(model(), name=name))) for name in ("A", "B")]
        self.assertEqual(self.race(*updates), [200, 409])
        self.assertEqual(len(self.request("history", dict(strategy_id=sid))["items"]), 2)
        self.request("delete", dict(strategy_id=sid, expected_revision=1), 409)
        changes = [edit(self.state()), edit(self.state())]
        for i, c in enumerate(changes):
            c["catalog"]["services"][0]["name"] = f"tab-{i}"
        self.assertEqual(self.race(*[("catalog", c) for c in changes]), [200, 409])
        assign = dict(binding_id=TCP, strategy_id=sid, revision=1,
                      expected_generation=2, accept_needs_review=True)
        result = self.race(("assign", assign), ("delete", dict(strategy_id=sid, expected_revision=2)))
        self.assertIn(result, [[200, 404], [200, 409]])
        self.restart()
        self.assertEqual(assignments(self.state())[TCP]["strategy_id"] == sid, result == [200, 409])
        with contextlib.closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchone(), ("ok",))

    def test_http(self):
        for key, status in [("Authorization", 401), ("Origin", 403), ("Host", 403), ("Content-Type", 415)]:
            self.request("list", {}, status, headers={key: "bad"})
            self.request("list", {}, status, duplicate=key)
        self.request("state", status=401, headers={"Authorization": None})
        self.request("state?x", status=403)
        self.request("list?x", {}, 403)
        self.request("list", {}, 405, method="PUT")
        self.request("list", b" " * 2049, 413)
        self.request("create", b" " * 262145, 413)
        self.assertFalse(self.db.exists())
        self.assertEqual(len(self.request("methods")["methods"]), 26)
        self.request("list", dict(limit=51), 400)
        self.request("list", dict(offset=0, unknown=1), 400)
        self.stop()
        self.start("mock")
        self.request("state", status=404, store=False)

    def test_bounded_worker(self):
        self.state()
        with contextlib.closing(sqlite3.connect(self.db, timeout=1)) as db:
            db.execute("BEGIN EXCLUSIVE")
            barrier = threading.Barrier(12, timeout=5)

            def blocked(_):
                barrier.wait()
                return self.request("list", {}, None)

            with concurrent.futures.ThreadPoolExecutor(12) as pool:
                statuses = list(pool.map(blocked, range(12)))
            self.assertEqual(set(statuses), {429, 503})
        self.assertEqual(self.state()["catalog_generation"], 1)

    def test_definition_order_preserves_confirmation(self):
        for key in (TCP, QUIC):
            self.request("unassign", dict(binding_id=key,
                                           expected_generation=self.state()["catalog_generation"]))
        change = edit(self.state())
        catalog = change["catalog"]
        catalog["domain_lists"].append(dict(id="more-video", domains=["more.example"]))
        video = next(c for s in catalog["services"] if s["id"] == "youtube"
                     for c in s["components"] if c["id"] == "video")
        video["domain_list_ids"].append("more-video")
        result = self.request("catalog", change)
        pair = dict(binding_id=TCP, strategy_id="split", revision=1,
                    expected_generation=result["catalog_generation"])
        self.assertEqual(self.request("assess", pair)["assignment"]["status"], "needs_review")
        self.request("assign", dict(**pair, accept_needs_review=True))
        before = self.state()
        change = edit(before)
        change["catalog"]["domain_lists"].reverse()
        self.assertTrue(self.request("catalog", change)["changed"])
        self.restart()
        after = self.state()
        self.assertEqual(after["catalog"], change["catalog"])
        self.assertEqual(assignments(before), assignments(after))
        change = edit(after)
        change["catalog"]["domain_lists"][0]["domains"].append("new.example")
        self.assertEqual(self.request("catalog", change, 409)["code"], "review_assignments")
        self.assertEqual(self.state(), after)

    def test_damaged_history_and_selection_on_reopen(self):
        sid = self.copy()
        self.stop()
        original = self.db.read_bytes()
        for sql, args in [
            ("DELETE FROM strategy_revisions WHERE strategy_id=?", (sid,)),
            ("UPDATE strategy_revisions SET revision=2 WHERE strategy_id=?", (sid,)),
            ("UPDATE strategy_revisions SET steps_json='[]' WHERE strategy_id=?", (sid,)),
            ("UPDATE rules SET selected_strategy_id='datagram' WHERE id=?", (TCP,)),
        ]:
            with self.subTest(sql=sql):
                self.db.write_bytes(original)
                with contextlib.closing(sqlite3.connect(self.db)) as db, db:
                    db.execute("PRAGMA foreign_keys=ON")
                    self.assertEqual(db.execute(sql, args).rowcount, 1)
                    self.assertEqual(db.execute("PRAGMA integrity_check").fetchall(), [("ok",)])
                    self.assertFalse(db.execute("PRAGMA foreign_key_check").fetchall())
                damaged = self.db.read_bytes()
                self.start()
                try:
                    self.assertEqual(self.request("state", status=503)["code"], "unavailable")
                    self.request("copy", dict(strategy_id="split", revision=1), 503)
                    self.assertIsNone(self.request("state", management=True)["state"]["pending"])
                finally:
                    self.stop()
                self.assertEqual(self.db.read_bytes(), damaged)
        self.db.write_bytes(original)
        self.start()
        self.assertEqual(len(self.request("list", {})["items"]), 7)

    def test_private_files(self):
        self.state()
        self.assertEqual(self.db.stat().st_mode & 0o7777, 0o600)
        self.assertEqual(self.db.parent.stat().st_mode & 0o7777, 0o700)
        before = self.db.read_bytes()
        self.db.parent.chmod(0o755)
        self.request("state", status=503)
        self.db.parent.chmod(0o700)
        sidecar = self.db.with_name("library.sqlite3-journal")
        sidecar.symlink_to(self.db)
        self.request("copy", dict(strategy_id="split", revision=1), 503)
        sidecar.unlink()
        self.assertEqual(self.db.read_bytes(), before)

    def test_m3c_independent(self):
        self.state()
        for decision in ["rollback", "confirm"]:
            plan = self.request("preview", dict(source="candidate", id="demo-v2"), management=True)
            self.request("apply", dict(plan=plan["plan"]), management=True)
            pending = self.request("state", management=True)["state"]["pending"]
            with contextlib.closing(sqlite3.connect(self.db, timeout=1)) as db:
                db.execute("BEGIN EXCLUSIVE")
                self.request("copy", dict(strategy_id="split", revision=1), 503)
                self.request(decision, dict(id=pending["id"], generation=pending["generation"]),
                             management=True)
                self.assertIsNone(self.request("state", management=True)["state"]["pending"])
            self.assertEqual(len(self.request("list", {})["items"]), 6)
        self.stop()
        self.db.chmod(0o644)
        self.start()
        self.request("state", status=503)
        self.assertIsNone(self.request("state", management=True)["state"]["pending"])


if __name__ == "__main__":
    unittest.main()

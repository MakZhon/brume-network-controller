"""Offline CLI acceptance checks; run after building all three debug examples."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
BIN = ROOT / "controller/target/debug/examples"
EX = ROOT / "docs/examples"
D = EX / "m3f2"
BASE = D / "demo.json"
COPIES = D / "copies"


def invoke(*args, data=b"", program="m3f_plan"):
    return subprocess.run([BIN / program, *args], input=data,
                          capture_output=True, timeout=5)


class PlanTests(unittest.TestCase):
    def ok(self, *args, **kw):
        r = invoke(*args, **kw)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def error(self, *args, message, **kw):
        r = invoke(*args, **kw)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(r.stdout, b"")
        self.assertIn(message, r.stderr)

    def test_demos_and_hostlist(self):
        for path, copies, count in [(EX / "m3f/demo.json", EX / "m3a", 4),
                                    (BASE, COPIES, 5)]:
            rows = self.ok(copies, data=path.read_bytes(), program="m3f_preview")
            self.assertEqual(len(rows), count)
            p = self.ok("project", copies, path)
            self.assertEqual([r["binding_id"] for r in p["profiles"]],
                             [r["id"] for r in rows])
            if count == 4:
                self.assertEqual(p["profiles"][0]["checks"]["hostlist"]["status"], "unknown")
                self.assertNotIn("demo-page.invalid", json.dumps(p))
        for service in ("youtube", "discord"):
            data = (D / (service + ".json")).read_bytes()
            r = self.ok("explain", COPIES, BASE, data=data)
            self.assertEqual(r["outcome"], self.ok(COPIES, BASE, data=data, program="m3f_match"))

    def test_atomic(self):
        self.error("explain", COPIES, BASE, data=b" " * 4097, message=b"limits")
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "bad.json"
            path.write_bytes(b"{}")
            self.error("diff", COPIES, path, BASE, message=b"before:")
            self.error("diff", COPIES, BASE, path, message=b"after:")
            path.write_bytes(b" " * (256 * 1024 + 1))
            self.error("diff", COPIES, BASE, path, message=b"after:")
            c = json.loads(BASE.read_bytes())
            c["services"][0]["components"][0]["domains"] = ["googlevideo.com"]
            path.write_text(json.dumps(c))
            self.error("diff", COPIES, BASE, path, message=b"after: equal-priority conflict")
            (Path(root) / "demo.args").write_bytes((COPIES / "demo.args").read_bytes()
                                                  + b"\n--unknown=synthetic\n")
            self.error("project", root, BASE, message=b"partial")

    def test_shared_diff(self):
        self.assertEqual(self.ok("diff", COPIES, BASE, BASE)["changes"], [])
        with tempfile.TemporaryDirectory() as root:
            after = Path(root) / "after.json"
            c = json.loads(BASE.read_bytes())
            c["domain_lists"][0]["domains"].append("extra.test")
            after.write_text(json.dumps(c))
            args = ("diff", COPIES, BASE, after)
            r = invoke(*args)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout, invoke(*args).stdout)
            report = json.loads(r.stdout)
            self.assertEqual(len(report["selectors"]), 2)
            self.assertEqual([d["binding_id"] for d in report["changes"]],
                             ["youtube-video-quic", "youtube-video-tcp"])

    def test_m3f5_video_assignment(self):
        # One frozen pair of synthetic copies for every CLI comparison.
        with tempfile.TemporaryDirectory() as root:
            folder = Path(root)
            for name in ("demo", "video-alt"):
                (folder / f"{name}.args").write_bytes((COPIES / "demo.args").read_bytes())
            catalog = json.loads(BASE.read_bytes())
            catalog["strategies"].append(dict(id="video-alt-tcp", copy_id="video-alt", group=1))
            imported, assigned = folder / "imported.json", folder / "assigned.json"
            imported.write_text(json.dumps(catalog))
            target = next(r for r in catalog["bindings"] if r["id"] == "youtube-video-tcp")
            target["strategy_id"] = "video-alt-tcp"
            assigned.write_text(json.dumps(catalog))
            for a, b, changed in [(BASE, imported, False), (imported, assigned, True),
                                  (assigned, imported, True), (imported, BASE, False)]:
                report = self.ok("diff", folder, a, b)
                self.assertNotIn("evaluation_order", report)
                self.assertEqual([(r["binding_id"], r["fields"]) for r in report["changes"]],
                                 [("youtube-video-tcp", ["strategy_id", "action"])] if changed else [])
            for case in json.loads((EX / "m3f5/matrix.json").read_bytes()):
                with self.subTest(name=case["name"], query=case["query"]):
                    data = json.dumps(case["query"]).encode()
                    result = self.ok(folder, assigned, data=data, program="m3f_match")
                    outcome = self.ok("explain", folder, assigned, data=data)["outcome"]
                    expected = case.get("assigned", case["expected"])
                    for field in ("decision", "binding_id", "service_id", "component_id",
                                  "strategy", "reason", "filter", "evidence", "equivalent_bindings"):
                        self.assertEqual(outcome.get(field), result.get(field), field)
                        if field in expected:
                            self.assertEqual(result.get(field), expected[field], field)


if __name__ == "__main__":
    unittest.main()

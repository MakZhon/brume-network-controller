"""Run from the repository root after building the m3f_methods example."""
import json
from pathlib import Path
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
CLI = Path("controller/target/debug/examples/m3f_methods")


class Methods(unittest.TestCase):
    def run_cli(self, *args, raw="", reject=False):
        result = subprocess.run([CLI, *args], input=raw.encode(), capture_output=True, timeout=10)
        if reject:
            self.assertGreater(result.returncode, 0, raw)
            self.assertEqual(result.stdout, b"")
            self.assertTrue(result.stderr)
            return
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def valid(self, raw, compatibility="unknown"):
        report = self.run_cli("check", raw=raw)
        self.assertIs(report["valid"], True)
        self.assertIs(report["tested"], False)
        self.assertEqual(report["compatibility"], compatibility)
        self.assertEqual(report["checked"], sorted(a["key"] for a in json.loads(raw)["arguments"]))

    def test_catalog(self):
        catalog = self.run_cli("list")
        self.assertEqual(catalog["builtin_revision"], "bnc-2026-12-28.2")
        methods = [m for m in catalog["methods"] if m["source"] == "builtin"]
        self.assertEqual(len(methods), 26)
        self.assertEqual(sum(len(m["parameters"]) for m in methods), 86)

        def field(method, key):
            shown = self.run_cli("show", method)
            return next(p["field"] for p in shown["parameters"] if p["key"] == key)

        cutoff = field("wssize_fixer", "cutoff")["cutoff"]
        self.assertEqual((cutoff["min"], cutoff["max"]), (0, 2147483647))
        self.assertCountEqual([m["mode"] for m in cutoff["modes"] if m["name"]], "ndbsp")
        kinds = {"rnd": False, "rndsni": False, "sni": True}
        for method in ("syndata", "fake"):
            if method == "fake":
                kinds.update(dupsid=False, padencap=False)
            ops = field(method, "tls_mod")["tls_mod"]
            self.assertEqual({o["kind"]: o["requires_hostname"] for o in ops}, kinds)
        for method in ("fakeddisorder", "multidisorder_legacy", "multidisorder"):
            self.assertEqual(field(method, "seqovl"), "position")
        for method in ("fakedsplit", "multisplit"):
            self.assertEqual(field(method, "seqovl"), "integer")

    def test_examples(self):
        for name, invalid in {
            "cutoff": [{"mode": "x", "value": 1}, ["n", 1], {"mode": "n", "value": -1}],
            "fallback": ["../backup", "", False],
            "syndata": [[{"kind": "dupsid"}], [{"kind": "padencap"}], []],
            "fake": [[{"kind": "rnd", "hostname": None}], [{"kind": "sni"}], "rnd"],
            "seqovl": [0, "1", False],
            "host": ["*.test", "192.0.2.1", "$host"],
            "dn": [0, 65, "1"],
        }.items():
            with self.subTest(name=name):
                raw = (HERE / f"{name}.json").read_text()
                expected = {"missing": ["resource:backup"]} if name == "fallback" else "unknown"
                self.valid(raw, expected)
                call = json.loads(raw)
                for value in invalid:
                    call["arguments"][-1]["value"] = value
                    self.run_cli("check", raw=json.dumps(call), reject=True)

    def test_duplicates(self):
        for name, key in [("syndata", '"kind": "rnd"'), ("cutoff", '"value": 0')]:
            raw = (HERE / f"{name}.json").read_text()
            self.run_cli("check", raw=raw.replace(key, f"{key}, {key}"), reject=True)

    def test_previous_examples(self):
        for name, expected in [("unknown", "unknown"), ("match", "fixture_match"),
                               ("missing", {"missing": ["function:drop"]})]:
            self.valid((HERE.parent / "m3f6" / f"{name}.json").read_text(), expected)


if __name__ == "__main__":
    unittest.main()

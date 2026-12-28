"""Independent offline CLI checks. Run from the repository root after cargo build."""
import json
from pathlib import Path
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
BIN = Path("controller/target/debug/examples/m3f_methods")
HTTP, TLS = "http_request", "client_hello"
CONTEXTS = {
    "host": [HTTP, TLS], "endhost": [HTTP, TLS], "sld": [HTTP, TLS],
    "midsld": [HTTP, TLS], "endsld": [HTTP, TLS],
    "method": [HTTP], "extlen": [TLS], "sniext": [TLS],
}
SCALARS = {
    ("multidisorder", "seqovl"), ("multidisorder_legacy", "seqovl"),
    ("hostfakesplit", "midhost"), ("hostfakesplit", "disorder_after"),
    ("fakedsplit", "pos"), ("fakeddisorder", "pos"), ("fakeddisorder", "seqovl"),
}
LISTS = {"multisplit": (1, 32), "multidisorder": (1, 32),
         "multidisorder_legacy": (1, 32), "tcpseg": (2, 2)}


def marker(name="host", offset=0):
    return dict(marker=name, offset=offset)


def request(value, method="multisplit", event="data", key="pos"):
    return dict(schema=1, method=method, event=event, transport="tcp",
                arguments=[dict(key=key, value=value)])


class Positions(unittest.TestCase):
    def cli(self, *args, raw=b"", reject=False, reason=""):
        p = subprocess.run([BIN, *args], input=raw, capture_output=True, timeout=10)
        if reject:
            self.assertGreater(p.returncode, 0, raw)
            self.assertEqual(p.stdout, b"")
            self.assertTrue(p.stderr)
            self.assertIn(reason.encode(), p.stderr)
            self.assertNotIn(b"PRIVATE_TEST", p.stderr)
            self.assertNotIn(b"panicked", p.stderr)
            return
        self.assertEqual(p.returncode, 0, (raw, p.stderr))
        return json.loads(p.stdout)

    def check(self, call, reject=False, reason=""):
        result = self.cli("check", raw=json.dumps(call).encode(), reject=reject, reason=reason)
        if not reject:
            self.assertIs(result["valid"], True)
            self.assertIs(result["tested"], False)
            self.assertEqual(result["checked"], sorted(arg["key"] for arg in call["arguments"]))
        return result

    def test_list_show_and_contexts(self):
        catalog = self.cli("list")
        self.assertEqual(catalog["builtin_revision"], "bnc-2026-12-28.1")
        self.assertEqual(catalog["custom_revision"], "custom-1")
        self.assertEqual(catalog["group_catalog"]["revision"], "groups-2026-12-28.2")
        meta = catalog["position_catalog"]
        self.assertEqual(meta["schema"], 1)
        self.assertEqual(meta["revision"], "positions-2026-12-28.1")
        self.assertEqual(meta["unit"], "bytes")
        self.assertEqual(meta["symbolic_transport"], "tcp")
        self.assertEqual(meta["numeric"], dict(min=-(2**31), max=2**31-1, zero_allowed=False))
        self.assertEqual(meta["offset"], dict(min=-32768, max=32767))
        self.assertEqual(len(meta["markers"]), 8)
        self.assertEqual({m["id"]: m["contexts"] for m in meta["markers"]}, CONTEXTS)
        singles, lists = set(), {}
        for method in catalog["methods"]:
            name = method["id"]
            self.assertEqual(self.cli("show", name), method)
            for param in method["parameters"]:
                field = param["field"]
                if field == "position":
                    singles.add((name, param["key"]))
                elif isinstance(field, dict) and "positions" in field:
                    self.assertEqual(param["key"], "pos")
                    self.assertEqual(param["required"], name == "tcpseg")
                    lists[name] = (field["positions"]["min"], field["positions"]["max"])
        self.assertEqual(singles, SCALARS)
        self.assertEqual(lists, LISTS)
        for name, contexts in CONTEXTS.items():
            for event in (HTTP, TLS, "data"):
                rejected = event != "data" and event not in contexts
                result = self.check(request([1, marker(name)], event=event), rejected, "pos[1]")
                if not rejected:
                    s = result["symbolic_positions"]
                    self.assertEqual(s["possible_contexts"], contexts if event == "data" else [event])
                    self.assertIs(s["context_check_required"], event == "data")
                    self.assertEqual(s["items"], [dict(field="pos", index=1, marker=name,
                                                       offset=0, resolution="not_computed")])

    def test_lengths_order_and_bounds(self):
        for method, (lo, hi) in LISTS.items():
            for n in (0, 1, 2, 3, 32, 33):
                self.check(request([marker()] * n, method), not lo <= n <= hi)
            for index in (0, 1):
                pair = [-1, -1]
                pair[index] = marker("endhost", -3)
                r = self.check(request(pair, method))
                self.assertEqual(r["symbolic_positions"]["items"][0]["index"], index)
        for offset in (-32769, -32768, 0, 32767, 32768):
            for method, key in SCALARS:
                self.check(request(marker(offset=offset), method, TLS, key),
                           not -32768 <= offset <= 32767, key)
        for n in (-(2**31)-1, -(2**31), -32769, -1, 0, 1, 32768, 2**31-1, 2**31):
            good = -(2**31) <= n < 2**31 and n != 0
            result = self.check(request([n, n], "tcpseg"), not good, "pos[0]")
            if good:
                self.assertEqual(set(result), {"valid", "checked", "checked_groups",
                                              "declared_groups_only", "release", "compatibility", "tested"})
        r = self.check(request([marker(), 1, marker(), marker("sld"), -1]))
        self.assertEqual([x["index"] for x in r["symbolic_positions"]["items"]], [0, 2, 3])

    def test_fixtures_groups_inventory_and_conflicts(self):
        self.check(json.loads((HERE / "mixed.json").read_text()))
        self.check(json.loads((HERE / "conflict.json").read_text()), True, "pos[1]")
        data = json.loads((HERE / "data.json").read_text())
        r = self.check(data)
        self.assertEqual(r["compatibility"], "fixture_match")
        self.assertEqual(r["checked_groups"], {"payload": ["payload"]})
        self.assertEqual(r["symbolic_positions"]["possible_contexts"], [HTTP])
        self.assertIs(r["symbolic_positions"]["context_check_required"], True)
        self.assertNotIn("index", r["symbolic_positions"]["items"][0])
        data["inventory"]["resources"] = []
        self.assertEqual(self.check(data)["compatibility"], {"missing": ["resource:sample"]})
        data["inventory"]["complete"] = False
        self.assertEqual(self.check(data)["compatibility"], "unknown")
        data["arguments"][0]["value"] = marker("extlen")
        self.check(data, True, "seqovl")
        del data["group_arguments"]
        self.assertEqual(self.check(data)["symbolic_positions"]["possible_contexts"], [TLS])
        data["arguments"][1]["value"] = [marker("method")]
        self.check(data, True, "pos[0]")
        data["arguments"].reverse()
        self.check(data, True, "seqovl")

    def test_strict_json(self):
        malformed = [
            None, True, False, 0, 1.0, "host+1", "1", "", ["host", 1], {}, {"marker": "host"},
            {"offset": 0}, dict(marker(), extra="PRIVATE_TEST"), {"mode": "n", "value": 0},
            {"kind": "rnd"}, {"delta": 1, "min": 1, "max": 2},
            *(marker(m) for m in ("abs", "Host", "", "PRIVATE_TEST", None, 1, True, {"host": None})),
            *(marker(offset=v) for v in (None, False, "0", 0.5, 1.0, [], {}, 2**64)),
        ]
        for v in malformed:
            self.check(request([1, v]), True, "pos[1]")
            self.check(request(v, "fakedsplit"), True, "pos")
        for duplicate in ('"marker":"host"', r'"mark\u0065r":"host"', '"offset":1', r'"off\u0073et":1'):
            for call, label in [(request([1, marker()]), "pos[1]"),
                                (request(marker(), "fakedsplit"), "pos")]:
                raw = json.dumps(call).replace('"marker":', duplicate + ',"marker":')
                self.cli("check", raw=raw.encode(), reject=True, reason=label)
        valid = json.dumps(request([marker()])).encode().ljust(16384)
        self.cli("check", raw=valid)
        self.cli("check", raw=valid + b" ", reject=True)

    def test_separate_types(self):
        for method, event, key, old in [
            ("syndata", "syn", "tls_mod", [{"kind": "rnd"}]),
            ("wssize_fixer", "data", "cutoff", {"mode": "n", "value": 0}),
            ("wssize", "data", "forced_cutoff", ["http_req"]),
            ("oob", "data", "urp", 0),
            ("multisplit", "data", "seqovl", 0),
            ("fakedsplit", "data", "seqovl", 0),
        ]:
            self.check(request(old, method, event, key))
            for bad in (marker(), [marker()]):
                self.check(request(bad, method, event, key), True)
        self.check(request([{"kind": "rnd"}, marker()], "syndata", "syn", "tls_mod"), True)
        self.check(request([marker(), {"kind": "rnd"}]), True, "pos[1]")
        self.check(request([marker()], "tcpseg"), True, "pos")
        self.check(dict(request([], "tcpseg"), arguments=[]), True, "required: pos")


if __name__ == "__main__":
    unittest.main()

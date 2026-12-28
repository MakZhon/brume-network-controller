"""Run from the repository root after building m3f_methods."""
import json
from pathlib import Path
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
DOCS = HERE.parents[1]
BIN = Path("controller/target/debug/examples/m3f_methods")


def call(value):
    return dict(schema=1, method="oob", transport="tcp", event="data",
                arguments=[dict(key="urp", value=value)])


def field_type(field):
    if isinstance(field, str):
        return field
    (kind, spec), = field.items()
    if kind in ("range", "positions"):
        return f"{kind} {spec['min']}…{spec['max']}"
    if kind == "bytes":
        return f"bytes {spec}"
    if kind in ("choice", "choices"):
        return kind + " " + ", ".join(spec)
    if kind == "tls_mod":
        return kind + " " + ", ".join(op["kind"] for op in spec)
    return kind


def rows(path):
    for line in path.read_text(encoding="utf8").splitlines():
        if line.startswith("| "):
            yield [s.strip() for s in line.strip("|").split("|")]


class Urgent(unittest.TestCase):
    def cli(self, *args, data=b"", error=None):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        p = subprocess.run([BIN, *args], input=raw, capture_output=True, timeout=10)
        if error is not None:
            self.assertGreater(p.returncode, 0, raw)
            self.assertEqual(p.stdout, b"")
            self.assertIn(error.encode(), p.stderr)
            self.assertNotIn(b"panicked", p.stderr)
            return
        self.assertEqual(p.returncode, 0, (raw, p.stderr))
        return json.loads(p.stdout)

    def check(self, data):
        r = self.cli("check", data=data)
        self.assertIs(r["valid"], True)
        self.assertIs(r["tested"], False)
        self.assertEqual(r["checked"], sorted(a["key"] for a in data["arguments"]))
        self.assertEqual(r["checked_groups"], {})
        return r

    def test_metadata(self):
        c = self.cli("list")
        self.assertEqual((c["schema"], c["builtin_revision"]), (1, "bnc-2026-12-28.2"))
        m = self.cli("show", "oob")
        self.assertIn(m, c["methods"])
        self.assertEqual(m["groups"], ["rawsend", "reconstruct", "ipfrag", "fooling", "ip_id"])
        self.assertEqual((m["transports"], m["events"]), (["tcp"], ["data"]))
        char, byte, urp = m["parameters"]
        self.assertEqual(char["field"], {"bytes": 1})
        self.assertEqual(byte["field"], {"range": dict(min=0, max=255)})
        self.assertFalse(urp["required"])
        spec = urp["field"]["urgent_pointer"]
        self.assertEqual(spec["unit"], "bytes")
        self.assertEqual(spec["boundaries"], {"b": "Начало данных", "e": "Конец данных"})
        self.assertEqual((spec["numeric"]["min"], spec["numeric"]["max"]), (0, 65535))
        pos = spec["position"]
        self.assertEqual(pos["required"], ["marker", "offset"])
        self.assertEqual(pos["catalog"], "position_catalog")
        self.assertEqual(pos["offset"], c[pos["catalog"]]["offset"])

    def test_audit(self):
        methods = self.cli("list")["methods"]
        actual = [(m["id"], p["key"], field_type(p["field"]),
                   "да" if p["required"] else "нет") for m in methods for p in m["parameters"]]
        self.assertEqual(len(methods), 26)
        self.assertEqual(len({r[:2] for r in actual}), 86)
        self.assertEqual(len(actual), 86)
        notes = [r for r in rows(DOCS / "OPENCODE_M3F6D.md")
                 if len(r) == 3 and r[0] not in ("Метод", "---")]
        self.assertCountEqual([r[0] for r in notes], [m["id"] for m in methods])
        self.assertCountEqual([(m, k) for m, keys, _ in notes if keys != "—"
                               for k in keys.split(", ")], [r[:2] for r in actual])
        audit = list(rows(DOCS / "M3F6_PARAMETER_AUDIT.md"))[2:]
        for row in audit:
            self.assertEqual(len(row), 8)
            self.assertTrue(all(row))
        self.assertCountEqual([tuple(r[:4]) for r in audit], actual)
        empty = next(s for s in (DOCS / "M3F6_PARAMETER_AUDIT.md").read_text().splitlines()
                     if s.startswith("Без собственных ключей: "))
        self.assertCountEqual(empty.split(": ")[1].rstrip(".").split(", "),
                              [m for m, keys, _ in notes if keys == "—"])

    def test_legacy_and_boundaries(self):
        expected = dict(valid=True, tested=False, compatibility="unknown", release=None,
                        checked=[], checked_groups={},
                        declared_groups_only=["rawsend", "reconstruct", "ipfrag", "fooling", "ip_id"])
        self.assertEqual(self.check(dict(call(0), arguments=[])), expected)
        expected["checked"] = ["urp"]
        for n in (0, 1, 32768, 65535):
            self.assertEqual(self.check(call(n)), expected)
        for s, label in (("b", "begin"), ("e", "end")):
            self.assertEqual(self.check(call(s)), dict(expected, urgent_boundaries={"urp": label}))

    def test_contexts_and_inventory(self):
        http, tls = "http_request", "client_hello"
        for name in "host endhost sld midsld endsld method extlen sniext".split():
            contexts = ([http] if name == "method" else [tls] if name in ("extlen", "sniext")
                        else [http, tls])
            for offset in (-32768, 0, 32767):
                marker = dict(marker=name, offset=offset)
                r = self.check(call(dict(position=marker)))
                self.assertEqual(r["symbolic_positions"], dict(
                    items=[dict(marker, field="urp", resolution="not_computed")],
                    possible_contexts=contexts, context_check_required=True))
                self.assertNotIn("urgent_boundaries", r)
        data = json.loads((HERE / "marker.json").read_text())
        first = self.check(data)
        end = json.loads((HERE / "end.json").read_text())
        self.assertEqual(self.check(end)["compatibility"], "fixture_match")
        end["inventory"]["loaded_functions"] = []
        self.assertEqual(self.check(end)["compatibility"], {"missing": ["function:oob"]})
        end["inventory"]["complete"] = False
        self.assertEqual(self.check(end)["compatibility"], "unknown")
        self.assertEqual(self.check(data), first)

    def test_invalid(self):
        marker = dict(marker="host", offset=0)
        bad = [-1, 65536, "", "B", "E", "0", " b", "host", 1.0, None, True, marker,
               [], [marker], {}, {"b": None}, dict(position=marker, extra=True)]
        inner = [1, None, ["host", 0], {}, dict(marker="host"), dict(offset=0),
                 dict(marker, extra=1), dict(marker, marker={"host": None})]
        inner += [dict(marker, marker=m) for m in ("abs", "unknown", "b", "e")]
        inner += [dict(marker, offset=n) for n in (-32769, 32768, 0.0, None, True, "0")]
        for value in bad + [dict(position=x) for x in inner]:
            self.cli("check", data=call(value), error="urp")
        for change in (dict(transport="udp"), dict(event="http_request"), dict(event="client_hello"),
                       dict(arguments=call("b")["arguments"] * 2)):
            self.cli("check", data=dict(call("b"), **change), error="urp")
        payload = [dict(group="payload", arguments=[dict(key="payload", value=["http_req"])])]
        self.cli("check", data=dict(call("e"), group_arguments=payload), error="group")

    def test_duplicates_and_limit(self):
        raw = (HERE / "marker.json").read_bytes()
        for key, value in [(b"position", b'{"marker":"host","offset":0}'),
                           (b"marker", b'"host"'), (b"offset", b"0"), (b"key", b'"urp"')]:
            token = b'"' + key + b'":'
            for spelling in (key, b"\\u%04x" % key[0] + key[1:]):
                duplicate = b'"' + spelling + b'":' + value + b',' + token
                self.cli("check", data=raw.replace(token, duplicate), error="urp")
        full = raw.ljust(16384)
        self.assertEqual(self.cli("check", data=full), self.cli("check", data=raw))
        self.cli("check", data=full + b" ", error="too large")


if __name__ == "__main__":
    unittest.main()

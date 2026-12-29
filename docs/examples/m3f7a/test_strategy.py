"""Offline black-box contract. Run after building the examples listed in M3F.md."""
import json
from copy import deepcopy
from pathlib import Path
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
BIN = HERE.parents[2] / "controller/target/debug/examples"
RULES = HERE.parent / "m3f2"
TCP = "youtube-video-tcp"
QUIC = "youtube-video-quic"
SECRET = "PRIVATE_TEST"


def load(name="chain"):
    return json.loads((HERE / f"{name}.json").read_bytes())


def encode(data):
    return json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode()


def steps(q):
    return q["strategy"]["steps"]


def arg(key, value):
    return dict(key=key, value=value)


def external(key="blob"):
    return dict(source="external", key=key)


def assess(name=TCP, file=RULES / "demo.json", copies=RULES / "copies"):
    return ("assess", copies, file, name)


class Strategy(unittest.TestCase):
    def cli(self, data, error=None, args=("check",)):
        p = subprocess.run([BIN / "m3f_strategy", *args], timeout=5,
                           input=data if isinstance(data, bytes) else encode(data),
                           capture_output=True)
        if error:
            self.assertNotEqual(p.returncode, 0, p.stdout)
            self.assertEqual(p.stdout, b"")
            self.assertNotIn(SECRET.encode(), p.stderr)
            self.assertEqual(len(p.stderr.splitlines()), 1, p.stderr)
            d = json.loads(p.stderr)
            self.assertTrue(d["message"] and d["path"] and d["code"])
            if error is not True:
                self.assertEqual(d["code"], error, d)
            return d
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(p.stderr, b"")
        self.assertLessEqual(len(p.stdout), 512 * 1024)
        self.assertEqual(p.stdout.count(b"\n"), 1)
        self.assertTrue(p.stdout.endswith(b"\n"))
        result = json.loads(p.stdout)
        self.assertIs(result["valid"], True)
        self.assertIs(result["tested"], False)
        return result

    def test_examples(self):
        for name in ("chain", "external"):
            q = load(name)
            r = self.cli(q)
            self.assertEqual((r["strategy_id"], r["revision"]), ("sample-" + name, 1))
            self.assertEqual(r["compatibility"], "fixture_match")
            self.assertNotIn("binding", r)
            del q["inventory"]
            self.assertEqual(self.cli(q)["compatibility"], "unknown")
        a, b = self.cli(load())["steps"]
        self.assertEqual(a["outputs"], {"blob": "sample_copy"})
        self.assertEqual(b["inputs"], [dict(source="step", step_id="prepare",
                                             key="blob", name="sample_copy")])
        for step in (a, b):
            self.assertIn("result_not_guaranteed", step["warnings"])

    def test_order_and_reuse(self):
        q = load()
        steps(q).append(dict(deepcopy(steps(q)[1]), id="again"))
        steps(q)[2]["arguments"].append(arg("optional", False))
        r = self.cli(q)
        self.assertEqual(r["compatibility"], "fixture_match")
        self.assertEqual([s["number"] for s in r["steps"]], [1, 2, 3])
        self.assertEqual(r["steps"][2]["checked"], ["blob", "optional"])
        q = load("plain")
        for order in (["first", "second"], ["second", "first"]):
            result = self.cli(q)["steps"]
            self.assertEqual([s["id"] for s in result], order)
            self.assertIn("message_unknown", result[0]["warnings"])
            steps(q).reverse()

    def test_dependency_diagnostics(self):
        q = load()
        steps(q).reverse()
        err = self.cli(q, "forward_reference")
        self.assertEqual((err["step_id"], err["step_number"], err["related_step_id"],
                          err["path"]), ("use", 1, "prepare", "strategy.steps[0].inputs[0].step_id"))
        steps(q).pop()
        q["inventory"]["resources"] = ["sample_copy"]
        steps(q)[0]["arguments"].append(arg("optional", True))
        self.cli(q, "unknown_step")
        link = steps(q)[0]["inputs"][0]
        link["step_id"] = "use"
        self.cli(q, "self_reference")
        link["step_id"] = "../" + SECRET
        self.cli(q, "invalid_input")
        q = load()
        a, b = steps(q)
        b["arguments"][0]["value"] = "other"
        self.cli(q, "output_mismatch")
        a.update(method="drop", arguments=[])
        self.cli(q, "no_output")

    def test_inputs_outputs_cycle_and_conflict(self):
        q = load()
        a, b = steps(q)
        a["arguments"].append(arg("fallback", "seed"))
        a["inputs"] = [external("fallback")]
        self.assertEqual(self.cli(q)["compatibility"], {"missing": ["resource:seed"]})
        a["inputs"].append(external())
        self.cli(q, "unexpected_input")
        a["inputs"].pop()
        b.update(method="tls_client_hello_clone",
                 arguments=[arg("blob", "seed"), arg("fallback", "sample_copy")],
                 inputs=[dict(key="fallback", source="step", step_id="prepare")])
        self.cli(q, "ambiguous_resource")
        a["inputs"][0].update(source="step", step_id="use")
        self.cli(q, "forward_reference")
        q = load()
        a, b = steps(q)
        b["inputs"] = [external()]
        self.cli(q, "ambiguous_resource")
        steps(q).reverse()
        self.cli(q, "ambiguous_resource")
        steps(q)[0] = dict(a, id="other")
        self.cli(q, "duplicate_output")

    def test_middle_error_and_links(self):
        q = load()
        steps(q).insert(1, dict(id="mid", method=SECRET, arguments=[]))
        self.assertEqual(self.cli(q, "unknown_method")["step_number"], 2)
        steps(q)[1].update(method="drop", arguments=[arg(SECRET, False)])
        self.assertEqual(self.cli(q, "invalid_argument")["step_id"], "mid")
        q = load("external")
        step = steps(q)[0]
        for links in ([], [external(), external()], [external("other")],
                      [dict(external(), step_id="use")], [dict(key="blob", source="step")],
                      [dict(external(), source={"external": None})], [external()] * 33):
            step["inputs"] = links
            self.cli(q, True)
        step.pop("inputs")
        self.cli(q, "missing_input")

    def test_resource_matrix(self):
        # Explicit fixture, independent of list/show and of Rust field tags.
        matrix = {
            "tls_client_hello_clone": "fallback", "syndata": "blob", "fake": "blob",
            "multisplit": "blob seqovl_pattern", "multidisorder": "blob seqovl_pattern",
            "multidisorder_legacy": "seqovl_pattern", "hostfakesplit": "blob",
            "fakedsplit": "pattern seqovl_pattern blob", "fakeddisorder": "pattern seqovl_pattern blob",
            "tcpseg": "seqovl_pattern blob", "udplen": "pattern",
        }
        for method, fields in matrix.items():
            with self.subTest(method=method):
                q = load("external")
                if method == "syndata":
                    q["strategy"]["event"] = "syn"
                if method == "udplen":
                    q["strategy"].update(transport="udp", event="data")
                q["inventory"].update(loaded_functions=[method], resources=[])
                keys = fields.split()
                step = steps(q)[0]
                step.update(method=method, arguments=[arg(k, "sample") for k in keys],
                            inputs=[external(k) for k in keys])
                if method == "tls_client_hello_clone":
                    step["arguments"].append(arg("blob", "copy"))
                if method == "tcpseg":
                    step["arguments"].append(arg("pos", [1, 2]))
                r = self.cli(q)
                self.assertEqual(r["compatibility"], {"missing": ["resource:sample"]})
                self.assertEqual([x["key"] for x in r["steps"][0]["inputs"]], keys)
                for i in range(len(keys)):
                    bad = deepcopy(q)
                    steps(bad)[0]["inputs"].pop(i)
                    self.cli(bad, "missing_input")

    def test_inventory(self):
        q = load()
        inv = q["inventory"]
        for key in inv:
            other = deepcopy(q)
            del other["inventory"][key]
            self.assertEqual(self.cli(other)["compatibility"], "unknown")
            other["inventory"][key] = None
            self.cli(other, "invalid_inventory")
        inv["complete"] = False
        self.assertEqual(self.cli(q)["compatibility"], "unknown")
        inv.update(complete=True, resources=["sample_copy"])
        self.assertEqual(self.cli(q)["compatibility"], "fixture_match")
        inv["loaded_functions"] = ["fake"]
        self.assertEqual(self.cli(q)["missing_steps"], {"function:tls_client_hello_clone": ["prepare"]})
        inv.update(loaded_functions=[], libraries=[])
        steps(q)[0].update(inputs=[external("fallback")])
        steps(q)[0]["arguments"].append(arg("fallback", "seed"))
        expected = {"function:fake": ["use"], "function:tls_client_hello_clone": ["prepare"],
                    "library:zapret-antidpi.lua": ["prepare", "use"],
                    "library:zapret-lib.lua": ["prepare", "use"], "resource:seed": ["prepare"]}
        r = self.cli(q)
        self.assertEqual(r["missing_steps"], expected)
        self.assertEqual(r["compatibility"], {"missing": sorted(expected)})
        self.assertEqual(encode(r), encode(self.cli(q)))
        for key, val in (("resources", ["a", "a"]), ("libraries", [str(i) for i in range(65)]),
                         ("resources", ["../" + SECRET]), ("tested", True)):
            self.cli(dict(q, inventory=dict(inv, **{key: val})), "invalid_inventory")
        q = load("external")
        q["inventory"]["resources"] = []
        self.assertEqual(self.cli(q)["compatibility"], {"missing": ["resource:sample"]})
        q["inventory"]["resources"] = ["sample"]
        q["inventory"]["libraries"].remove("zapret-lib.lua")
        self.assertEqual(self.cli(q)["compatibility"], {"missing": ["library:zapret-lib.lua"]})

    def test_internal_patterns_and_group_dependencies(self):
        q = load()
        step = steps(q)[1]
        keys = ["pattern", "seqovl_pattern", "blob"]
        step.update(method="fakedsplit", arguments=[arg(k, "sample_copy") for k in keys],
                    inputs=[dict(key=k, source="step", step_id="prepare") for k in keys])
        q["inventory"]["loaded_functions"][1] = "fakedsplit"
        self.assertEqual(self.cli(q)["compatibility"], "fixture_match")
        group = dict(group="fooling", arguments=[arg("ip6_hopbyhop2", True)])
        step["group_arguments"] = [group]
        self.cli(q, "invalid_groups")
        group["arguments"].append(arg("ip6_hopbyhop", True))
        self.cli(q)
        group["arguments"].append(arg("ip6_hopbyhop", False))
        self.cli(q, "invalid_groups")
        step["group_arguments"] = [dict(group="payload", arguments=[arg("payload", ["http_req"])])]
        self.cli(q, "invalid_groups")

    def test_metadata_and_sizes(self):
        q = load("plain")
        s = q["strategy"]
        s.update(name="я"*64, description="я"*512, id="x"*48, revision=2**32-1)
        self.cli(q)
        for key, bad in (("name", [" ", "я"*65, "\na"]), ("description", ["я"*513, "\t", None]),
                         ("id", ["a.b", "x"*49, ""]), ("revision", [0, -1, 1.0, 2**32, True])):
            for value in bad:
                self.cli(dict(q, strategy=dict(s, **{key: value})), True)
        for n in (0, 1, 32, 33):
            s["steps"] = [dict(id=str(i), method="drop", arguments=[]) for i in range(n)]
            self.cli(q, n not in (1, 32))
        q = load()
        data = encode(q).ljust(256*1024)
        self.cli(data)
        self.cli(data+b" ", "request_limit")
        raw = encode(steps(q)[1])
        for extra in (0, 1):
            padded = raw[:-1].ljust(16*1024-1+extra) + b"}"
            self.cli(encode(q).replace(raw, padded), "step_limit" if extra else None)

    def test_strict_records(self):
        q = load()
        s = q["strategy"]
        a, b = steps(q)
        for record in (q, s, a, b["arguments"][0], b["inputs"][0], q["inventory"]):
            raw = encode(q)
            token = encode(record)
            key = next(iter(record))
            dup = b'{"\\u%04x%s":' % (ord(key[0]), key[1:].encode()) + encode(record[key]) + b"," + token[1:]
            for replacement in (dup, encode(list(record.values())), encode(dict(record, tested=True)), b"null"):
                self.cli(raw.replace(token, replacement, 1), True)
        for field in ("schema", "inventory", "event", "transport", "inputs", "group_arguments"):
            a[field] = None
            self.cli(q, True)
            del a[field]
        for key in ("event", "transport"):
            self.cli(dict(q, strategy=dict(s, **{key: {s[key]: None}})), True)
        self.cli(encode(q)+b"{}", True)
        self.cli(dict(q, compatibility="fixture_match"), True)
        a["id"] = b["id"]
        self.cli(q, "duplicate_step")
        a["id"] = "bad.id"
        self.cli(q, "invalid_step")
        a["id"] = "prepare"
        b["arguments"] *= 2
        self.cli(q, "invalid_argument")

    def test_urp_and_groups(self):
        q = load("plain")
        step = steps(q)[0]
        step.update(method="oob", arguments=[arg("urp", "e")],
                    group_arguments=[dict(group="rawsend", arguments=[arg("repeats", 2)])])
        self.assertEqual(self.cli(q)["steps"][0]["urgent_boundaries"], {"urp": "end"})
        group = step["group_arguments"][0]
        entry = group["arguments"][0]
        for record in (group, entry):
            for replacement in (list(record.values()), dict(record, extra=SECRET)):
                self.cli(encode(q).replace(encode(record), encode(replacement)), "invalid_groups")
        for key in (b"group", b"value"):
            token = b'"' + key + b'":'
            duplicate = b'"\\u%04x%s":0,' % (key[0], key[1:]) + token
            self.cli(encode(q).replace(encode(group), encode(group).replace(token, duplicate)), "invalid_groups")
        entry["value"] = -1
        self.cli(q, "invalid_groups")
        step.pop("group_arguments")
        for value in (65536, {"marker": "host", "offset": 0}, {"position": 1}, None):
            step["arguments"][0]["value"] = value
            self.cli(q, "invalid_argument")
        step["arguments"][0]["value"] = {"position": {"marker": "host", "offset": 0}}
        self.cli(q)
        self.cli(encode(q).replace(b'"offset":', b'"off\\u0073et":1,"offset":'), "invalid_argument")

    def test_data_requires_at_least_one_possible_step(self):
        q = load("plain")
        first, second = steps(q)
        q["strategy"]["steps"] = [first]
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "policy.json"
            catalog = json.loads((RULES / "demo.json").read_bytes())
            binding = next(b for b in catalog["bindings"] if b["id"] == TCP)
            binding["filter"]["protocol"] = "tls"
            file.write_bytes(encode(catalog))

            def expect(rule, status, reason):
                r = self.cli(q, args=assess(rule, file))
                b = r.pop("binding")
                self.assertEqual((b["status"], b["reason"]), (status, reason))
                self.assertEqual(r, self.cli(q))

            def payload(value):
                return [dict(group="payload", arguments=[arg("payload", [value])])]

            # Numeric positions produce no symbolic report.
            first["group_arguments"] = payload("http_req")
            expect(TCP, "incompatible", "no_applicable_step")
            del first["group_arguments"]
            first["arguments"][0]["value"] = [dict(marker="method", offset=0)]
            expect(TCP, "incompatible", "no_applicable_step")
            second["group_arguments"] = payload("tls_client_hello")
            steps(q).append(second)
            expect(TCP, "needs_review", "event_uncertain")
            steps(q).reverse()
            expect(TCP, "needs_review", "event_uncertain")
            q["strategy"].update(transport="udp", steps=[
                dict(id="one", method="udplen", arguments=[], group_arguments=payload("dht"))
            ])
            expect(QUIC, "incompatible", "no_applicable_step")
            steps(q)[0]["group_arguments"] = payload("quic_initial")
            expect(QUIC, "needs_review", "event_uncertain")

    def test_active_plan_is_read_only(self):
        def snapshot():
            files = {f: f.read_bytes() for f in RULES.rglob("*") if f.is_file()}
            result = subprocess.check_output([BIN/"m3f_match", RULES/"copies", RULES/"demo.json"],
                                             input=files[RULES/"youtube.json"], timeout=5)
            return files, result
        before = snapshot()
        q = load()
        for name, status, reason in ((TCP, "needs_review", "protocol_unspecified"),
                                     (QUIC, "incompatible", "transport_mismatch")):
            r = self.cli(q, args=assess(name))
            self.assertEqual(r["binding"], dict(id=name, service_id="youtube", component_id="video",
                                                status=status, reason=reason))
        self.cli(q, "binding_not_active", assess(SECRET))
        self.cli(q, "read_error", assess(file=HERE/SECRET))
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp)/"rules.json"
            catalog = json.loads(before[0][RULES/"demo.json"])
            binding = next(b for b in catalog["bindings"] if b["id"] == TCP)
            q["inventory"]["loaded_functions"] = []
            for protocol in ("tls", "http"):
                binding["filter"]["protocol"] = protocol
                file.write_bytes(encode(catalog))
                for event, expected in (("client_hello", "tls"), ("http_request", "http"), ("data", None)):
                    data = q if event == "client_hello" else load("plain")
                    data["strategy"]["event"] = event
                    r = self.cli(data, args=assess(file=file))
                    status = "needs_review" if not expected else "compatible" if expected == protocol else "incompatible"
                    self.assertEqual(r["binding"]["status"], status)
                    if data is q:
                        self.assertIn("missing", r["compatibility"])
            binding["enabled"] = False
            file.write_bytes(encode(catalog))
            self.cli(q, "binding_not_active", assess(file=file))
            catalog["strategies"][0]["group"] = 999
            file.write_bytes(encode(catalog))
            self.cli(q, "invalid_policy", assess(file=file))
            file.write_bytes(b" " * (256*1024+1))
            self.cli(q, "invalid_policy", assess(file=file))
        self.assertEqual(before, snapshot())


if __name__ == "__main__":
    unittest.main()

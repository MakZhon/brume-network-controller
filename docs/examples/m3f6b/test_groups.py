"""Offline checks for the M3F.6b editor subset. Run from the project root."""
import json
from pathlib import Path
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
BIN = Path("controller/target/debug/examples/m3f_methods")
GROUPS = ["direction", "payload", "fooling", "ip_id", "rawsend", "reconstruct", "ipfrag"]
AUTO = {"delta": 0, "min": 1, "max": 255}


def argument(key, value):
    return {"key": key, "value": value}


def request(group, values, transport="tcp", event="data"):
    return dict(schema=1, method="fake", transport=transport, event=event,
                arguments=[argument("blob", "sample")],
                group_arguments=[dict(group=group, arguments=[argument(k, v) for k, v in values.items()])])


class Groups(unittest.TestCase):
    def cli(self, *args, raw="", reject=False, context=""):
        p = subprocess.run([BIN, *args], input=raw.encode(), capture_output=True, timeout=10)
        if reject:
            self.assertGreater(p.returncode, 0, raw)
            self.assertEqual(p.stdout, b"")
            self.assertTrue(p.stderr)
            self.assertIn(context, p.stderr.decode())
            self.assertNotIn(b"PRIVATE_INPUT", p.stderr)
            return
        self.assertEqual(p.returncode, 0, (raw, p.stderr))
        return json.loads(p.stdout)

    def verify(self, call, ok=True, context="", compatibility="unknown"):
        r = self.cli("check", raw=json.dumps(call), reject=not ok, context=context)
        if ok:
            checked = {g["group"]: sorted(a["key"] for a in g["arguments"])
                       for g in call.get("group_arguments", [])}
            self.assertIs(r["valid"], True)
            self.assertIs(r["tested"], False)
            self.assertEqual(r["checked"], sorted(a["key"] for a in call["arguments"]))
            self.assertEqual(r["checked_groups"], checked)
            declared = GROUPS if call["method"] == "fake" else GROUPS[:2]
            self.assertEqual(r["declared_groups_only"], [g for g in declared if g not in checked])
            self.assertEqual(r["compatibility"], compatibility)

    def field(self, group, key, value, ok=True, transport="tcp", event="data"):
        values = {key: value}
        if group == "ipfrag" and key != "ipfrag":
            values["ipfrag"] = "ipfrag2"
        self.verify(request(group, values, transport, event), ok, f"{group}.{key}")

    def test_examples_and_list(self):
        catalog = self.cli("list")
        self.assertEqual(catalog["declared_groups"], GROUPS)
        self.assertEqual(catalog["builtin_revision"], "bnc-2026-12-28.1")
        self.assertEqual(catalog["custom_revision"], "custom-1")
        shared = catalog["group_catalog"]
        self.assertEqual(shared["schema"], 1)
        self.assertEqual(shared["revision"], "groups-2026-12-28.2")
        self.assertEqual([g["id"] for g in shared["groups"]], GROUPS)
        for method in catalog["methods"]:
            self.assertEqual(self.cli("show", method["id"]), method)
        for name in ["drop", "all", "udp", "rejected"]:
            data = json.loads((HERE / f"{name}.json").read_text())
            self.verify(data, name != "rejected", "payload.payload",
                        "fixture_match" if name == "all" else "unknown")

    def test_shared_field_meanings(self):
        groups = self.cli("list")["group_catalog"]["groups"]
        fields = {(g["id"], p["key"]): p for g in groups for p in g["parameters"]}
        offset = fields["fooling", "tcp_ts"]
        move = fields["fooling", "tcp_ts_up"]
        self.assertIn("range", offset["field"])
        self.assertIn("поправк", offset["description"].lower())
        self.assertEqual(move["field"], "flag")
        self.assertIn("Timestamp", move["name"])
        self.assertIn("в начало", move["description"])
        self.assertIn("сохраняется", move["description"])
        remember = fields["ip_id", "ip_id_conn"]
        self.assertIn("IPv4 ID", remember["name"])
        self.assertIn("между пакетами", remember["description"])

    def test_numeric_fields(self):
        for group, key, lo, hi in [
            ("fooling", "ip_ttl", 1, 255), ("fooling", "ip6_ttl", 1, 255),
            ("rawsend", "repeats", 1, 16), ("rawsend", "fwmark", 0, 2**32 - 1),
            ("ipfrag", "ipfrag_next", 0, 255),
            *(("fooling", k, -(2**31), 2**31 - 1) for k in ("tcp_seq", "tcp_ack", "tcp_ts")),
        ]:
            for n in (lo, hi):
                self.field(group, key, n)
            for n in (lo - 1, hi + 1, False, float(lo), str(lo), None):
                self.field(group, key, n, False)
            if key.startswith("tcp_"):
                self.field(group, key, 0, False, "udp")
        self.field("rawsend", "fwmark", 2**31)
        for bad in ["0xff", "1/2", 2**64]:
            self.field("rawsend", "fwmark", bad, False)
        for t in ("tcp", "udp"):
            key = f"ipfrag_pos_{t}"
            for n in (8, 16, 65528):
                self.field("ipfrag", key, n, True, t)
            for n in (7, 9, 65527, 65529, 65536, 0, -8, 8.0, "8", True):
                self.field("ipfrag", key, n, False, t)
            self.field("ipfrag", key, 8, False, "udp" if t == "tcp" else "tcp")
        call = request("rawsend", {"fwmark": 2**31})
        call.update(method="multisplit", arguments=[argument("seqovl", 2**31)])
        self.verify(call, False)

    def test_auto_ttl(self):
        for prefix in ("ip", "ip6"):
            key = prefix + "_autottl"
            for delta in (-255, 0, 255):
                for limit in (1, 255):
                    self.field("fooling", key, dict(delta=delta, min=limit, max=limit))
            for name, lo, hi in [("delta", -255, 255), ("min", 1, 255), ("max", 1, 255)]:
                for value in (lo - 1, hi + 1, 1.0, "1", True, None):
                    self.field("fooling", key, {**AUTO, name: value}, False)
                self.field("fooling", key, {k: v for k, v in AUTO.items() if k != name}, False)
            for bad in [dict(AUTO, min=2, max=1), dict(AUTO, extra=1), [0, 1, 255], "0:1-255"]:
                self.field("fooling", key, bad, False)
            self.both_orders("fooling", {key: AUTO, prefix + "_ttl": 1}, False)
        self.both_orders("fooling", {"ip_autottl": AUTO, "ip6_ttl": 1}, True)

    def both_orders(self, group, fields, ok):
        for values in (fields, dict(reversed(list(fields.items())))):
            self.verify(request(group, values), ok)

    def test_flags_and_dependencies(self):
        for group, keys in {
            "fooling": "ip6_hopbyhop ip6_destopt ip6_routing ip6_ah tcp_md5 tcp_ts_up tcp_nop_del",
            "ipfrag": "ipfrag_disorder", "reconstruct": "badsum",
        }.items():
            for key in keys.split():
                for flag in (False, True):
                    self.field(group, key, flag)
                for bad in (0, 1, "true", "0x01", None):
                    self.field(group, key, bad, False)
                if key.startswith("tcp_"):
                    self.field(group, key, False, False, "udp")
        for group, key, parent, yes, no in [
            ("ip_id", "ip_id_conn", "ip_id", "seq", "zero"),
            ("fooling", "ip6_hopbyhop2", "ip6_hopbyhop", True, False),
            ("fooling", "ip6_destopt2", "ip6_destopt", True, False),
        ]:
            self.field(group, key, False)
            for bad in (True, 1, "false"):
                self.field(group, key, bad, False)
            self.both_orders(group, {key: True, parent: yes}, True)
            self.both_orders(group, {key: True, parent: no}, False)
        self.verify(request("ipfrag", {"ipfrag_disorder": False}), False, "ipfrag.ipfrag")
        self.both_orders("ipfrag", {"ipfrag_disorder": False, "ipfrag": "ipfrag2"}, True)

    def test_choices_and_interface(self):
        for group, key, options in [
            ("direction", "dir", ["in", "out", "any"]),
            ("ip_id", "ip_id", ["seq", "rnd", "zero", "none"]),
            ("ipfrag", "ipfrag", ["ipfrag2"]),
        ]:
            for v in options:
                self.field(group, key, v)
            for v in ("", "PRIVATE_INPUT", options[0].upper(), [options[0]], {options[0]: None}):
                self.field(group, key, v, False)
        for name in ("a", "1", "x.-_9", "a" * 15):
            self.field("rawsend", "ifout", name)
        for bad in ("", "x" * 16, "_a", ".a", "-a", "я", "a b", "a:b", "../a", "x\n", 1):
            self.field("rawsend", "ifout", bad, False)
        for group, key in [("fooling", "fool"), ("ipfrag", "ipfrag_pos_icmp"), ("ipfrag", "ipfrag_pos")]:
            for v in (False, 8, "PRIVATE_INPUT", None, {}, []):
                self.field(group, key, v, False)

    def test_lists(self):
        for key in ("tcp_flags_set", "tcp_flags_unset"):
            flags = "FIN SYN RST PSH ACK URG ECE CWR".split()
            self.field("fooling", key, flags)
            self.field("fooling", key, flags, False, "udp")
            for bad in ([], ["PUSH"], ["psh"], ["ACK", "ACK"], ["ACK", 1], "ACK"):
                self.field("fooling", key, bad, False)
        for other in ("ACK", "SYN"):
            self.both_orders("fooling", {"tcp_flags_set": ["ACK"], "tcp_flags_unset": [other]}, other != "ACK")
        for t, event, values, ok in [
            ("tcp", "data", ["http_req", "tls_client_hello"], True),
            ("udp", "data", ["quic_initial", "dht"], True),
            ("tcp", "http_request", ["tls_client_hello"], False),
            ("tcp", "client_hello", ["http_req"], False),
            ("tcp", "client_hello", ["tls_client_hello"], True),
            ("udp", "dht", ["quic_initial"], False),
            ("udp", "client_hello", ["quic_initial"], False),
            ("tcp", "syn", ["http_req"], False), ("tcp", "syn_ack", ["http_req"], False),
        ]:
            self.field("payload", "payload", values, ok, t, event)
        for bad in ("http_req", "http_req,tls_client_hello", ["all"], [], ["http_req", 1],
                    ["http_req", "http_req"], ["dht", "http_req"], ["quic_initial"]):
            self.field("payload", "payload", bad, False)

    def test_structure_and_limits(self):
        call = request("direction", {"dir": "in"})
        group = call["group_arguments"][0]
        raw = json.dumps(call)
        exact = raw.ljust(16384)
        self.cli("check", raw=exact)
        self.cli("check", raw=exact + " ", reject=True)
        for bad in (None, {}, [None], [group, group], [group] * 8,
                    [dict(group, arguments=[])], [dict(group, arguments=None)],
                    [dict(group, arguments=[argument("dir", "in")] * 35)],
                    [dict(group, extra=0)], [dict(group, group={"direction": None})],
                    [{"group": "direction"}], [["direction", group["arguments"]]],
                    [dict(group, arguments=[["dir", "in"]])],
                    [dict(group, arguments=[dict(argument("dir", "out"), extra=0)])]):
            self.verify(dict(call, group_arguments=bad), False)
        for name, values in [("PRIVATE_INPUT", {"dir": "in"}), ("direction", {"blob": "sample"}),
                             ("direction", {"PRIVATE_INPUT": 1}), ("direction", {"payload": ["http_req"]})]:
            self.verify(request(name, values), False)
        self.verify(dict(call, arguments=call["arguments"] + [argument("dir", "in")]), False)
        self.verify(dict(call, arguments=call["arguments"] * 33), False)
        pair = request("rawsend", {"ifout": "x"})
        pair["group_arguments"] += request("rawsend", {"repeats": 1})["group_arguments"]
        self.verify(pair, False, "duplicate group")
        self.verify(dict(call, group_arguments=[dict(group, arguments=group["arguments"] * 2)]), False)

    def test_duplicate_json_keys(self):
        raw = json.dumps(request("fooling", {"ip_autottl": AUTO}))
        for name, escaped, value in [
            ("group_arguments", r"group_argum\u0065nts", "[]"),
            ("group", r"gr\u006fup", '"fooling"'), ("key", r"k\u0065y", '"ip_autottl"'),
            ("value", r"val\u0075e", json.dumps(AUTO)), ("min", r"m\u0069n", "1"),
        ]:
            for duplicate in (name, escaped):
                needle = f'"{name}":'
                self.assertIn(needle, raw)
                bad = raw.replace(needle, f'"{duplicate}":{value},{needle}')
                self.cli("check", raw=bad, reject=True)


if __name__ == "__main__":
    unittest.main()

"""Optional end-to-end checks after building the debug example in WSL."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


HERE = Path(__file__).resolve().parent
PREVIEW = HERE.parents[2] / "controller/target/debug/examples/m3f_preview"


class PreviewTests(unittest.TestCase):
    def assemble(self, root):
        return subprocess.run(
            [sys.executable, HERE / "assemble.py", root], capture_output=True, timeout=5
        )

    def test_demo(self):
        result = self.assemble(HERE)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, (HERE / "demo.json").read_bytes())

    def test_filter_lists_and_atomic_conflict(self):
        root = HERE.parent / "m3f2"
        result = self.assemble(root)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, (root / "demo.json").read_bytes())
        catalog = json.loads(result.stdout)
        catalog["services"][0]["components"][0]["domains"] = ["r.googlevideo.com"]
        result = subprocess.run(
            [PREVIEW, root / "copies"], input=json.dumps(catalog).encode(),
            capture_output=True, timeout=5
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        for token in (b"youtube-web", b"youtube-video-tcp", b"r.googlevideo.com"):
            self.assertIn(token, result.stderr)

    def test_layout_does_not_break_a_large_valid_catalog(self):
        # One active row keeps the result below the 8192-domain limit.
        domains = [f"{i:x}.io" for i in range(8100)]
        bindings = [
            f"  - {{id: b{i}, service_id: a, component_id: w, strategy_id: t, "
            f"filter: {{transport: tcp, port: 443}}, priority: 1, "
            f"enabled: {'true' if i == 0 else 'false'}}}"
            for i in range(500)
        ]
        docs = {
            "services": "services: [{id: a, name: A, components: [{id: w, domains: ["
            + ",".join(domains) + "]}]}]",
            "strategies": "strategies: [{id: t, copy_id: demo-v2, group: 1}]",
            "bindings": "bindings:\n" + "\n".join(bindings),
        }
        with tempfile.TemporaryDirectory() as tmp:
            for name, text in docs.items():
                data = text.encode()
                self.assertLessEqual(len(data), 64 * 1024)
                (Path(tmp) / (name + ".yaml")).write_bytes(data)
            result = self.assemble(tmp)
        self.assertEqual(result.returncode, 0, result.stderr)
        pretty = json.dumps(json.loads(result.stdout), indent=2)
        self.assertGreater(len(pretty.encode()), 256 * 1024)
        self.assertLessEqual(len(result.stdout), 256 * 1024)
        preview = subprocess.run(
            [PREVIEW, HERE.parent / "m3a"], input=result.stdout,
            capture_output=True, timeout=5
        )
        self.assertEqual(preview.returncode, 0, preview.stderr)
        rows = json.loads(preview.stdout)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["domains"], sorted(domains))

    def test_invalid_catalog_has_no_partial_output(self):
        for name, old, new, reason in [
            ("bindings", "service_id: discord", "service_id: unknown", b"binding-004"),
            ("bindings", "component_id: web", "component_id: video", b"binding-004"),
            ("strategies", "copy_id: demo-v2", "copy_id: missing", b"unknown copy_id"),
            ("bindings", "port: 443", "port: 80", b"incompatible"),
            ("bindings", "priority: 130", "priority: 010", None),
            ("bindings", "enabled: true", "enabled: on", None),
            ("bindings", "priority: 130", "priority: 130\n    priority: 131", None),
        ]:
            with self.subTest(change=new), tempfile.TemporaryDirectory() as tmp:
                for path in HERE.glob("*.yaml"):
                    text = path.read_text(encoding="utf-8")
                    if path.stem == name:
                        self.assertIn(old, text)
                        # Change only the last occurrence to exercise late failures.
                        before, _, after = text.rpartition(old)
                        text = before + new + after
                    (Path(tmp) / path.name).write_text(text, encoding="utf-8")
                result = self.assemble(tmp)
                if reason:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    result = subprocess.run(
                        [PREVIEW, HERE.parent / "m3a"], input=result.stdout,
                        capture_output=True, timeout=5
                    )
                    self.assertIn(reason, result.stderr)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")


if __name__ == "__main__":
    unittest.main()

"""Optional WSL-only bridge from local YAML documents to JSON on stdout."""
import json
import sys
from pathlib import Path

import yaml

# Same byte budget as policy::MAX_INPUT, including the trailing newline.
MAX_JSON_BYTES = 256 * 1024


class Loader(yaml.SafeLoader):
    def compose_node(self, parent, index):
        if self.check_event(yaml.AliasEvent) or self.peek_event().tag:
            raise ValueError("Aliases and explicit tags are unsupported")
        node = super().compose_node(parent, index)
        # PyYAML otherwise silently interprets e.g. 010 as 8 and "on" as true.
        if node.tag == "tag:yaml.org,2002:int" and not (
            node.value.isdecimal() and (node.value == "0" or not node.value.startswith("0"))
        ):
            raise ValueError("Expected a decimal unsigned integer")
        if node.tag == "tag:yaml.org,2002:bool" and node.value not in ("true", "false"):
            raise ValueError("Expected true or false")
        return node

    def construct_mapping(self, node, deep=False):
        if not isinstance(node, yaml.MappingNode):
            raise ValueError("Expected a mapping")
        result = {}
        for key, value in node.value:
            name = self.construct_object(key)
            if not isinstance(name, str) or name in result:
                raise ValueError("Expected unique string keys")
            result[name] = self.construct_object(value, deep=deep)
        return result


def assemble(root):
    result = {}
    for name in ("services", "strategies", "bindings", "domain_lists", "ip_lists"):
        try:
            with (root / (name + ".yaml")).open("rb") as stream:
                raw = stream.read(65537)
        except FileNotFoundError:
            if name in ("domain_lists", "ip_lists"):
                continue
            raise
        if len(raw) > 65536:
            raise ValueError("Input too large")
        doc = yaml.load(raw, Loader=Loader)
        if not isinstance(doc, dict) or list(doc) != [name]:
            raise ValueError("Unexpected document")
        result.update(doc)
    return result


if __name__ == "__main__":
    if len(sys.argv) > 2:
        sys.exit("Usage: assemble.py [directory]")
    try:
        root = Path(sys.argv[1]) if len(sys.argv) == 2 else Path(__file__).parent
        catalog = assemble(root)
        data = (json.dumps(catalog, allow_nan=False, indent=2) + "\n").encode("ascii")
        if len(data) > MAX_JSON_BYTES:
            compact = json.dumps(
                catalog, allow_nan=False, ensure_ascii=False, separators=(",", ":")
            )
            data = (compact + "\n").encode("utf-8")
        if len(data) > MAX_JSON_BYTES:
            sys.exit("M3F JSON exceeds 256 KiB even in compact form")
        sys.stdout.buffer.write(data)
    except (ValueError, OSError, TypeError, RecursionError, yaml.YAMLError):
        sys.exit("Cannot read M3F YAML documents")

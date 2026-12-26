#!/usr/bin/env python3
"""Check named theorem roots and axioms before running leanchecker --from-export."""

import argparse
import json
from pathlib import Path

ALLOWED = {("propext",), ("Quot", "sound"), ("Classical", "choice")}


def check(path: Path, roots: list[str]) -> None:
    missing = {tuple(root.split(".")) for root in roots}
    names = {0: ()}
    with path.open(encoding="utf-8") as stream:
        if "meta" not in json.loads(stream.readline()):
            raise ValueError("missing Lean export metadata")
        for line in stream:
            item = json.loads(line)
            if "in" in item:
                # Lean distinguishes numeric and string components, even ones containing dots.
                part = item["str"] if "str" in item else item["num"]
                component = part["str"] if "str" in item else part["i"]
                names[item["in"]] = (*names[part["pre"]], component)
            elif "axiom" in item:
                name = names[item["axiom"]["name"]]
                if name not in ALLOWED:
                    raise ValueError(f"unexpected axiom {'.'.join(map(str, name))}")
            elif "thm" in item:
                missing.discard(names[item["thm"]["name"]])
    if missing:
        raise ValueError("missing theorem(s) " + ", ".join(map(".".join, sorted(missing))))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export", type=Path)
    parser.add_argument("roots", nargs="+")
    args = parser.parse_args()
    try:
        check(args.export, args.roots)
    except (KeyError, OSError, TypeError, ValueError) as exc:
        parser.exit(1, f"{args.export}: {exc}\n")
    print(f"Checked {len(set(args.roots))} theorem root(s) and the axiom allowlist")

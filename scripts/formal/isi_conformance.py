#!/usr/bin/env python3
"""Write and check the conformance vectors of the Lean instruction models.

A conformance vector is a concrete run of a registered instruction model: a small world, one
instruction and the outcome the model computes (`formal/lean/Conformance`). The Rust test
`crates/iroha_core/tests/isi_conformance.rs` replays every vector against the handler. This script
keeps the committed vectors equal to what the current models compute. It fails when:

* a vector file of `formal/lean/vectors/` differs from the export of the current models (run with
  `--write` after changing a model or a case, then run the Rust test);
* a file is committed that no case module produces, or a produced file is missing (a file of
  `formal/lean/vectors/` is this checker's when it carries the conformance schema; other tools keep
  their own vector files there and are left alone);
* the Rust test does not read every vector file;
* a file is malformed: a wrong schema, a repeated case name, or an outcome that is neither a
  refusal class nor a successor world.

Usage: isi_conformance.py [--check] [--write] [--no-build]
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal" / "lean"
VECTORS = LEAN / "vectors"
RUST_TEST = ROOT / "crates" / "iroha_core" / "tests" / "isi_conformance.rs"
SCHEMA = "iroha.isi_conformance.v1"
#: What a successful vector records about the world afterwards.
SUCCESSOR = {
    "accounts",
    "balances",
    "controls",
    "metadata",
    "domains",
    "definition_owners",
    "registry_entities",
    "ownership_rows",
    "nft_metadata",
    "registry_metadata",
    "active_triggers",
    "nfts",
    "permissions",
    "roles",
    "role_definitions",
    "supplies",
}
ERRORS = {
    "not_found",
    "already_exists",
    "unauthorized",
    "arithmetic",
    "spec",
    "policy",
    "invalid_parameter",
    "malformed",
    "verification",
    "closed",
}


class ConformanceError(Exception):
    """The exporter did not produce vectors."""


def export(build: bool) -> dict[str, dict]:
    """Build the case library and return every vector file as the models compute it."""
    if build:
        subprocess.run(["lake", "build", "Conformance"], cwd=LEAN, check=True)
    done = subprocess.run(
        ["lake", "env", "lean", "tools/Conformance.lean"],
        cwd=LEAN,
        check=False,
        capture_output=True,
        text=True,
    )
    if done.returncode:
        raise ConformanceError(f"Lean vector export failed:\n{done.stdout}{done.stderr}")
    for line in done.stdout.splitlines():
        if line.startswith("{"):
            return json.loads(line)
    raise ConformanceError(f"the export printed no vectors: {done.stdout[-2000:]}")


def render(content: dict) -> str:
    """The committed text of one vector file."""
    return json.dumps(content, indent=1, ensure_ascii=False) + "\n"


def shape_problems(name: str, content: dict) -> list[str]:
    """Structural problems of one vector file."""
    problems = []
    if content.get("schema") != SCHEMA:
        problems.append(f"{name}: schema is not {SCHEMA}")
    seen = set()
    for case in content.get("cases", []):
        label = case.get("name", "?")
        if label in seen:
            problems.append(f"{name}: case {label} is repeated")
        seen.add(label)
        outcome = case.get("outcome", {})
        if set(outcome) == {"err"}:
            if outcome["err"] not in ERRORS:
                problems.append(f"{name}: case {label} refuses with unknown class {outcome['err']}")
        elif set(outcome) == {"ok"}:
            if set(outcome["ok"]) != SUCCESSOR:
                problems.append(f"{name}: case {label} has an incomplete successor world")
        else:
            problems.append(f"{name}: case {label} has no outcome")
    if not seen:
        problems.append(f"{name}: no cases")
    return problems


def rust_files() -> set[str]:
    """Vector files the Rust test reads."""
    source = RUST_TEST.read_text(encoding="utf-8")
    match = re.search(r"const VECTORS: &\[&str\] = &\[(.*?)\];", source, re.DOTALL)
    if match is None:
        return set()
    return {Path(path).name for path in re.findall(r'"formal/lean/vectors/([^"]+)"', match.group(1))}


def owned_files() -> dict[str, str]:
    """The committed vector files of this checker: those that carry its schema."""
    owned = {}
    for path in sorted(VECTORS.glob("*.json")):
        text = path.read_text(encoding="utf-8")
        try:
            content = json.loads(text)
        except json.JSONDecodeError:
            continue
        if isinstance(content, dict) and content.get("schema") == SCHEMA:
            owned[path.name] = text
    return owned


def problems_of(produced: dict[str, dict], committed: dict[str, str], read: set[str]) -> list[str]:
    """Differences between the export, the committed files and the Rust test."""
    problems = []
    for name, content in sorted(produced.items()):
        problems += shape_problems(name, content)
        if name not in committed:
            problems.append(f"{name} is not committed; run with --write")
        elif committed[name] != render(content):
            problems.append(f"{name} is stale: the models now compute other outcomes; run with --write")
        if name not in read:
            problems.append(f"{name} is not read by {RUST_TEST.relative_to(ROOT)}")
    for name in sorted(set(committed) - set(produced)):
        problems.append(f"{name} is committed but no case module produces it")
    for name in sorted(read - set(produced)):
        problems.append(f"the Rust test reads {name}, which no case module produces")
    return problems


def main(argv: list[str] | None = None) -> int:
    """Entry point."""
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--check", action="store_true", help="verify without writing (default)")
    parser.add_argument("--write", action="store_true", help="rewrite the vector files")
    parser.add_argument("--no-build", action="store_true", help="use the already built Lean project")
    options = parser.parse_args(argv)
    produced = export(build=not options.no_build)
    if options.write:
        VECTORS.mkdir(exist_ok=True)
        for stale in owned_files():
            if stale not in produced:
                (VECTORS / stale).unlink()
        for name, content in produced.items():
            (VECTORS / name).write_text(render(content), encoding="utf-8")
    committed = owned_files()
    problems = problems_of(produced, committed, rust_files())
    cases = sum(len(content["cases"]) for content in produced.values())
    refusals = sum(
        1 for content in produced.values() for case in content["cases"] if "err" in case["outcome"]
    )
    print(f"{cases} vectors in {len(produced)} files, {refusals} of them refusals")
    for problem in problems:
        print(f"error: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())

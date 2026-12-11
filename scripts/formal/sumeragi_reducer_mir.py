"""Read the pinned compiler's unoptimized MIR for the production Sumeragi library."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path

from isi_catalog import ROOT


class Unsupported(ValueError):
    """The compiler output is outside the audited MIR fragment."""


def compile_library(package: str, output: Path) -> None:
    """Emit production MIR with identical compiler flags for the reducer and node."""
    pinned = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    rustc = subprocess.check_output(["rustup", "which", "--toolchain", pinned, "rustc"],
                                    text=True, cwd=ROOT).strip()
    version = subprocess.check_output([rustc, "--version"], text=True, cwd=ROOT).split()
    if version[:2] != ["rustc", pinned]:
        raise Unsupported("unexpected Rust compiler version")
    env = {**os.environ, "RUSTC": rustc, "CARGO_ENCODED_RUSTFLAGS": ""}
    subprocess.run(
        ["cargo", f"+{pinned}", "rustc", "--locked", "-p", package,
         "--lib", "--profile", "dev", "--", "-Copt-level=0", "-Cdebug-assertions=yes",
         "-Coverflow-checks=yes", "-Cpanic=unwind", f"--emit=mir={output}"],
        cwd=ROOT, env=env, check=True,
    )


def compile_mir() -> str:
    """Read the reducer's MIR while retaining the worktree's ordinary Cargo target."""
    with tempfile.TemporaryDirectory(prefix="sumeragi-reducer-mir-") as directory:
        output = Path(directory) / "core.mir"
        compile_library("iroha_sumeragi", output)
        return output.read_text(encoding="utf-8")


def method(mir: str, path: str, name: str, signature: str) -> str:
    """Resolve an inherent or derived method by its compiler owner location and full ABI."""
    header = (r"^fn [\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::"
              + re.escape(name + signature) + r" \{$")
    hits = list(re.finditer(header, mir, re.M))
    if len(hits) != 1:
        raise Unsupported(f"expected exactly one {path}::{name}{signature}")
    end = mir.find("\n}", hits[0].end())
    if end < 0:
        raise Unsupported(f"unterminated MIR item {name}")
    return mir[hits[0].start():end + 2]


def blocks(item: str) -> dict[str, list[str]]:
    """Return every instruction of every normal block. Keep cleanup blocks out of normal edges."""
    lines = item.splitlines()
    if not lines or lines[-1] != "}":
        raise Unsupported("unterminated MIR body")
    first = next((i for i, line in enumerate(lines) if re.match(r"    bb\d+", line)), None)
    if first is None:
        raise Unsupported("missing basic block")
    result: dict[str, list[str]] = {}
    seen: set[str] = set()
    i = first
    while i < len(lines) - 1:
        if not lines[i]:
            i += 1
            continue
        header = re.fullmatch(r"    (bb\d+)( \(cleanup\))?: \{", lines[i])
        if not header or header[1] in seen:
            raise Unsupported(f"unexpected or duplicate block: {lines[i]}")
        seen.add(header[1])
        i += 1
        body = []
        while i < len(lines) - 1 and lines[i] != "    }":
            if not re.fullmatch(r"        \S.*;", lines[i]):
                raise Unsupported(f"unexpected MIR instruction: {lines[i]}")
            body.append(lines[i].strip())
            i += 1
        if not body or i >= len(lines) - 1:
            raise Unsupported(f"empty or unfinished {header[1]}")
        if not header[2]:
            result[header[1]] = body
        i += 1
    if "bb0" not in result:
        raise Unsupported("missing normal entry block")
    return result


def fields(mir: str, typ: str) -> dict[str, int]:
    """Recover the field order from rustc's named ADT aggregate rvalues."""
    pattern = r"^        _\d+ = " + re.escape(typ) + r" \{ (.*) \};$"
    layouts = set()
    for raw in re.findall(pattern, mir, re.M):
        names = []
        for field in re.split(r", (?=\w+: )", raw):
            binding = re.fullmatch(r"(\w+): (?:copy|move|const) .+", field)
            if not binding or binding[1] in names:
                raise Unsupported(f"unexpected {typ} aggregate field {field}")
            names.append(binding[1])
        layouts.add(tuple(names))
    if len(layouts) != 1:
        raise Unsupported(f"no unique MIR aggregate layout for {typ}")
    return {name: index for index, name in enumerate(layouts.pop())}


def main() -> None:
    """Emit one production library's MIR to a named file for the checks that accept one."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--emit", nargs=2, metavar=("PACKAGE", "OUT"), required=True,
                        help="write the MIR of iroha_sumeragi or iroha_core to OUT")
    package, output = parser.parse_args().emit
    if package not in ("iroha_sumeragi", "iroha_core"):
        raise SystemExit(f"unsupported package {package}")
    compile_library(package, Path(output).resolve())


if __name__ == "__main__":
    main()

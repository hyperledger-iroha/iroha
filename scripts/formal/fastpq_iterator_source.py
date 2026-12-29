#!/usr/bin/env python3
"""Match the pinned rustdoc source to the iterator grammar in Lean.

The library uses iterator! for both Iter and IterMut. Instantiate the
shared next method using the immutable invocation, preserving both arms
of T::IS_ZST. All helper definitions for Vec::deref down to transparent
pointer casts are copied in dependency order. The source file pins also
cover the other methods, intrinsic wrappers and the overflow attribute.
"""

from __future__ import annotations

import argparse
from hashlib import sha256
import html
from pathlib import Path
import re
import subprocess
import textwrap

ROOT = Path(__file__).resolve().parents[2]
TARGET = ROOT / "formal/lean/tools/FastpqIteratorSource.lean"
RUST = "58cf8f9c35b355199727627d07ae34a4e2846d67"
PINS = {
    "core/iter/adapters/enumerate": "b64a625b876695472133816d411fc3fce3e2d5221178ff30a34370ab24ab9c95",
    "core/slice/iter": "8f169b9da7f4226497e894409a0535a907a0f0f9660c916fb6b7732cd450345f",
    "core/slice/iter/macros": "8db181ab6087b436dcc4c350efc7283ecc4912e34ca20d8bf7460fca5084c26c",
    "alloc/vec/mod": "e0c798ff16cf1770ef3266d28440d93dd65402b3afe1df4e184f15af17fb1e3e",
    "alloc/raw_vec/mod": "cda0e96514e65a55b8ed559b02b7bc5f2dcb7854695a501ac0b03b0eeab0361c",
    "core/ptr/non_null": "e113a530bc193a2092d58bf954df9dc6d5050327a1f2e5c8afde8affb75cb8d2",
    "core/ptr/unique": "1ad47a153caf5e6e3522baad25e0172aee4397c34b3401d5bc9cdf6a527c5b61",
}
# Inclusive pinned line ranges starting at the function signatures.
VEC = (
    ("core/ptr/non_null", 411, 418, "Pointer", "asPtr", "Pointer"),
    ("core/ptr/non_null", 512, 515, "Pointer", "retype", "Pointer"),
    ("core/ptr/unique", 117, 119, "OwnedPtr", "asNonNull", "Pointer"),
    ("core/ptr/unique", 150, 154, "OwnedPtr", "retype", "OwnedPtr"),
    ("alloc/raw_vec/mod", 610, 612, "Inner", "nonNull", "Pointer"),
    ("alloc/raw_vec/mod", 605, 607, "Inner", "toPtr", "Pointer"),
    ("alloc/raw_vec/mod", 295, 297, "Raw", "toPtr", "Pointer"),
    ("alloc/vec/mod", 1966, 1970, "Buffer", "asPtr", "Pointer"),
    ("alloc/vec/mod", 1848, 1867, "Buffer", "asSlice", "Slice"),
    ("alloc/vec/mod", 3851, 3853, "Buffer", "deref", "Slice"),
)


def rustdoc(page: str) -> str:
    if page.count("<code>") != 1 or page.count("</code>") != 1:
        raise ValueError("expected a single rustdoc source listing")
    data = page.split("<code>")[1].split("</code>")[0]
    data = re.sub(r"<a href=#[^>]+>\d+</a>", "", data)
    return html.unescape(re.sub(r"<[^>]*>", "", data))


def sources() -> dict[str, str]:
    version = subprocess.check_output(["rustc", "-Vv"], text=True)
    if f"commit-hash: {RUST}" not in version.splitlines():
        raise ValueError("requires the pinned rustc 1.99.1")
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    root = Path(sysroot) / "share/doc/rust/html/src"
    return {path: rustdoc((root / f"{path}.rs.html").read_text()) for path in PINS}


def body(text: str, start: int, end: int) -> str:
    lines = text.splitlines()[start-1:end]
    if len(lines) != end-start+1 or not lines[0].endswith(" {") or lines[-1].strip() != "}":
        raise ValueError("unexpected method boundary")
    raw = "\n".join(line for line in lines[1:-1]
                    if line.strip() and not line.lstrip().startswith("//"))
    if re.search(r"[^a-zA-Z0-9_ +!=.?:\n*;{},&<>()$\[\]]", raw) or "--" in raw:
        raise ValueError("unsupported Rust syntax")
    # Prevent the Lean lexer from consuming a dotted name or its '<*' operator.
    normalized = re.sub(r"(?<=[\w})])\.", " .", raw).replace("::<*", "::< *")
    return textwrap.indent(textwrap.dedent(normalized), "    ")


def fragments(code: dict[str, str]) -> dict[str, str]:
    for path, digest in PINS.items():
        if sha256(code[path].encode()).hexdigest() != digest:
            raise ValueError(f"pinned Rust source changed in {path}")
    source = code["core/slice/iter"]
    invocations = re.findall(
        r"iterator!\s*\{struct Iter -> (\*const T), &'a T, const, "
        r"\{/\* no mut \*/\}, (\w+), each_ref, \{", source,
    )
    if len(invocations) != 1:
        raise ValueError("ambiguous immutable iterator macro")
    ptr, into_ref = invocations[0]
    inner = body(code["core/slice/iter/macros"], 157, 192)
    if inner.count("$ptr") != 1 or inner.count("$into_ref") != 1:
        raise ValueError("unexpected iterator! substitution")
    inner = inner.replace("$ptr", " " + ptr).replace("$into_ref", into_ref)
    outer = body(code["core/iter/adapters/enumerate"], 79, 84)
    next_defs = f"""def sliceBody (env : Parameters) : Eval (Option Nat) := call (rBody!{{ env;
{inner}
  }})

def enumBody (env : Parameters) : Eval (Option (Nat × Nat)) := call (rBody!{{ env;
{outer}
  }})"""
    helpers = []
    for path, start, end, owner, name, ty in VEC:
        expr = body(code[path], start, end)
        helpers.append(f"def {owner}.{name} (self : {owner}) : {ty} := vExpr!{{\n{expr}\n  }}")
    return {"next": next_defs, "vec": "\n\n".join(helpers)}


def check(lean: str, code: dict[str, str]) -> None:
    for name, expected in fragments(code).items():
        start, end = f"-- BEGIN iterator-source {name}\n", f"\n-- END iterator-source {name}"
        if lean.count(start) != 1 or lean.count(end) != 1:
            raise ValueError(f"missing or duplicate {name} section")
        actual = lean.split(start)[1].split(end)[0]
        if actual != expected:
            raise ValueError(f"stale iterator {name} section")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.parse_args()
    check(TARGET.read_text(), sources())
    print("Matched the immutable slice iterator, checked Enumerate and ten Vec and pointer methods.")


if __name__ == "__main__":
    main()

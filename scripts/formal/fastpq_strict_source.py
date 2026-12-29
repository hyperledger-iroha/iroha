#!/usr/bin/env python3
"""Copy the 64-bit strict-key path into the local Rust grammar of FastpqStrictSource.

This extractor preserves each Rust expression, statement and branch. Lean
elaborates the bodies, including operator precedence and binding. Source text
outside the extracted portions is pinned separately to catch a change to the
field wrappers, import bindings, signatures, target selection or attributes.
"""

from __future__ import annotations

import argparse
from hashlib import sha256
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
ED = ROOT / "crates/iroha_crypto/src/signature/ed25519"
POINT = ED / "strict_point.rs"
FIELD = ED / "strict_point/field.rs"
TARGET = ROOT / "formal/lean/tools/FastpqStrictSource.lean"

# Review the omitted text against FiatPoint and FiatSource before changing either pin.
FIELD_SHELL = "f38881ba4666391d8f447156cb84785c8221f4ad88673ed8f184af2de817aa46"
POINT_SHELL = "6de33e140b6f428a80b8d9cb28b18952f148dd949de5dc21d868e53533be6570"
FUNCTIONS = {
    "pow_p58": "(self : Fp) : Fp",
    "is_canonical_encoding": "(bytes : Parts) : Bool",
    "sqrt": "(z : Fp) : Option Fp",
    "in_prime_preimage": "(up wp e : Fp) : Bool",
    "is_strict_encoding": "(bytes : Parts) : Bool",
}
CONSTANTS = ("ONE", "D", "A_MINUS_D", "A", "SQRT_M1", "TANGENT_SLOPE")


def normalize(text: str) -> str:
    """Remove line comments. No strings containing comment markers occur in this subset."""
    text = re.sub(r"//[^\n]*", "", text)
    if "/*" in text or "*/" in text or not text.isascii():
        raise ValueError("unsupported Rust lexical form")
    return "\n".join(line.rstrip() for line in text.splitlines() if line.strip())


def body(text: str, name: str) -> tuple[str, str]:
    """Keep the signature and outer braces in the pinned text, return the body verbatim."""
    hits = list(re.finditer(rf"\bfn {name}\([^{{\n]*\{{\n", text))
    if len(hits) != 1:
        raise ValueError(f"expected one definition of {name}")
    start = hits[0].end()
    depth = 1
    for end in range(start, len(text)):
        depth += (text[end] == "{") - (text[end] == "}")
        if depth == 0:
            break
    else:
        raise ValueError(f"unclosed {name}")
    fragment = text[start:end].rstrip()
    # Reject tokens outside the embedded expression language before splicing.
    if re.search(r"[^a-zA-Z0-9_ +!=.:\n*;|{},&()\[\]>\-]", fragment) or "--" in fragment:
        raise ValueError(f"unsupported token in {name}")
    # Lean reads x.foo as a dotted identifier. Whitespace preserves the Rust tokens.
    fragment = re.sub(r"(?<=[\w)\]])\.(?=[a-z])", " .", fragment)
    return text[:start] + text[end:], fragment


def constants(text: str, names: tuple[str, ...]) -> tuple[str, list[str]]:
    defs = []
    for name in names:
        pattern = rf'\bconst {name}: [^;]*?hex!\(\s*"([0-9a-f]{{64}})"\s*\)\);'
        hits = list(re.finditer(pattern, text))
        if len(hits) != 1:
            raise ValueError(f"expected one 32-byte literal for {name}")
        literal = hits[0]
        data = bytes.fromhex(literal[1])
        text = text[:literal.start(1)] + text[literal.end(1):]
        rows = [",".join(f"0x{v:02x}" for v in data[i:i+8]) for i in range(0, 32, 8)]
        defs.append(f"def {name} : Fp := FiatPoint.read\n  [" + ",\n   ".join(rows) + "] rfl")
    return text, defs


def sections(point: str, field: str) -> dict[str, str]:
    """Splice complete non-test Rust function bodies and the six byte literals."""
    field = normalize(field)
    point, marker, _ = point.partition("#[cfg(test)]\nmod tests {")
    if not marker:
        raise ValueError("unexpected strict_point test boundary")
    point = normalize(point)
    field, one = constants(field, CONSTANTS[:1])
    point, rest = constants(point, CONSTANTS[1:])
    definitions = []
    for name, signature in FUNCTIONS.items():
        if name == "pow_p58":
            field, fragment = body(field, name)
        else:
            point, fragment = body(point, name)
        definitions.append(f"def {name} {signature} := keyBody!{{\n{fragment}\n}}")
    for label, shell, expected in (("field", field, FIELD_SHELL), ("point", point, POINT_SHELL)):
        if sha256(shell.encode()).hexdigest() != expected:
            raise ValueError(f"{label} bindings or surrounding source changed")
    return {
        "constants": "\n\n".join(one + rest),
        "exponent": definitions[0],
        "predicate": "\n\n".join(definitions[1:]),
    }


def generate(template: str, point: str, field: str) -> str:
    """Only generated source blocks change. Their semantics and proofs are handwritten."""
    for name, data in sections(point, field).items():
        start = f"-- BEGIN strict-source {name}\n"
        end = f"-- END strict-source {name}\n"
        if template.count(start) != 1 or template.count(end) != 1:
            raise ValueError(f"missing or duplicate generated section {name}")
        before, after = template.split(start)
        if end not in after:
            raise ValueError(f"bad section boundaries for {name}")
        template = before + start + data + "\n" + end + after.split(end)[1]
    return template


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    current = TARGET.read_text()
    text = generate(current, POINT.read_text(), FIELD.read_text())
    if args.write:
        TARGET.write_text(text)
    elif text != current:
        parser.error(f"stale Rust source in {TARGET.name}")
    print(f"{len(FUNCTIONS)} complete Rust bodies, {len(CONSTANTS)} typed 32-byte literals")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Translate q77 typed frame coordinates before Norito serialization.

Check the closed Rust owners of every frame and the ordering of its fields.
The source rules stop at the typed context and slices passed to the codec.
See fastpq_payload_refinement for their widths and internal field order.
"""

import argparse
from pathlib import Path
import re
from string import Template

from fastpq_merkle_refinement import FUNCTIONS as MERKLE
from fastpq_schedule_refinement import FUNCTIONS as SCHEDULE
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/FrameBinding.lean"
FRAME = "compact_sha3.rs"
DIGEST = "../../../fastpq_isi/src/keccak256.rs"
BEGIN = "-- Begin translated frame fields.\n"
END = "-- End translated frame fields."

FUNCTIONS = {
    **{k: MERKLE[k] for k in ("shape", "frame", "hash_leaf", "hash_parent")},
    **{k: SCHEDULE[k] for k in ("chain", "owned", "hash")},
    "schema": (FRAME, "#[derive(Clone, Debug, NoritoSerialize)] pub(super) struct Frame<", None,
               """#[derive(Clone, Debug, NoritoSerialize)]
pub(super) struct Frame<'a> {
    kind: u8, oracle: u8, round: u8, level: u32, position: u32,
    output_bytes: u32, fields: BodyFields<'a>,
}"""),
    "constructor": (FRAME, "#[allow(clippy::too_many_arguments,", "Context",
                    """#[allow(clippy::too_many_arguments,
        reason = "one argument per canonical body field")]
#[allow(clippy::unused_self,
        reason = "body construction remains within its framing owner")]
pub(super) fn frame<'a>(
    &self, kind: u8, oracle: u8, round: u8, level: u32, position: u32,
    output_bytes: usize, fields: BodyFields<'a>,
) -> Frame<'a> {
    Frame {
        kind, oracle, round, level, position,
        output_bytes: u32::try_from(output_bytes).expect("fixed tape extent fits u32"),
        fields,
    }
}"""),
    "digest": (DIGEST, "#[must_use] pub const fn into_bytes(", "Sha3Digest256V1",
               """#[must_use]
pub const fn into_bytes(self) -> [u8; Self::BYTES] { self.0 }"""),
}

RULES = Template("""def domain : Tree → Nat × Nat
  | .row => ($row,0)
  | .pair => ($pair,0)
  | .fri j => ($fri,j.val)
  | .terminal => ($terminal,$last)
  | .ood => ($oodtag,0)

def leaf (ctx : Nat) (t : Tree) (i : Nat) (payload : Bytes) : Frame :=
  ⟨ctx,$leafKind,(domain t).1,(domain t).2,0,i,32,[payload]⟩

def parent (ctx : Nat) (t : Tree) (l i : Nat) (a b : Bytes) : Frame :=
  ⟨ctx,$parentKind,(domain t).1,(domain t).2,l,i,32,[a,b]⟩

def chain (ctx r : Nat) (raw root : Bytes) : Frame :=
  ⟨ctx,$chainKind,0,r,0,0,32,[raw,root]⟩

def draw (ctx r : Nat) (prev : Bytes) : Frame :=
  ⟨ctx,$drawKind,0,r,0,0,extent r,[prev]⟩
""")


def sources() -> dict[str, str]:
    """Read each source once, including the shared digest layout."""
    return {path: (SRC / path).read_text(encoding="utf-8")
            for path in {v[0] for v in FUNCTIONS.values()}}


def translate(files: dict[str, str]) -> str:
    """Extract each tag independently and check the surrounding token trees."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected, values = {}, {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        source = read_body(files[path], code[path], tag, owner, path)
        if key == "shape":
            pattern = (pattern.replace("Ok((1, 0,", "Ok(($row, 0,")
                       .replace("Ok((3, 0,", "Ok(($pair, 0,")
                       .replace("Ok((4, round,", "Ok(($fri, round,")
                       .replace("Ok((4, 5,", "Ok(($terminal, $last,"))
        for name, kind, param in (("frame", 1, "leafKind"), ("hash_parent", 2, "parentKind"),
                                  ("chain", 3, "chainKind"), ("owned", 4, "drawKind")):
            if key == name:
                pattern = re.sub(r"\.frame\(\s*" + str(kind) + ",", ".frame($" + param + ",", pattern)
        if "$" in pattern:
            chunks = re.split(r"\$([a-zA-Z]+)", _source_code(pattern))
            grammar = "".join(f"(?P<{v}>0|[1-9][0-9]{{0,2}})" if j % 2 else
                              re.escape(re.sub(r"\s+", "", v)) for j, v in enumerate(chunks))
            match = re.fullmatch(grammar, re.sub(r"\s+", "", _source_code(source)))
            if not match or any(int(x) > 255 for x in match.groupdict().values()):
                raise ValueError(f"unsupported frame construction in {key}")
            values.update(match.groupdict())
            pattern = Template(pattern).substitute(match.groupdict())
        actual[key], expected[key] = source, pattern
    size = "pub const BYTES: usize = 32;"
    hit = _declaration(code[DIGEST], size, "Sha3Digest256V1", DIGEST)
    actual["size"], expected["size"] = files[DIGEST][hit.start():hit.end()], size
    match_rust_tokens(actual, expected, ROOT)
    return RULES.substitute(values)


def check(files: dict[str, str], lean: str) -> None:
    """Reject ambiguous or stale Lean frame definitions."""
    if lean.count(BEGIN) != 1 or lean.count(END) != 1:
        raise ValueError("missing or duplicated frame markers")
    if lean.split(BEGIN)[1].split(END)[0] != translate(files):
        raise ValueError("Rust frame fields differ from FrameBinding.lean")


def main() -> None:
    """Check or print the specialized projection."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(translate(sources()), end="")
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"))
            print("Matched q77 leaf, parent, OOD, chain and challenge frame fields.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()

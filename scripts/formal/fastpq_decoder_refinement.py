#!/usr/bin/env python3
"""Check the source translation of FASTPQ's whole-tape decoder.

Translate only the recognized Rust subset. The checked token trees specify
the branches, iterator operations, error order and library calls. Extract
the numerical expressions and comparison operators into executable Lean.
Run lake build Fastpq and lake env leanchecker Fastpq separately.

The translator, name resolution, allocation success and standard library
contracts are trusted. The XOF is upstream of this byte-level statement.
"""

import argparse
from pathlib import Path
import re
from string import Template

from sumeragi_rust_source import (
    _declaration, _scope, _source_code, _token_pattern, match_rust_tokens, read_body,
)

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_isi/src"
LEAN = ROOT / "formal/lean/Fastpq/Security/DecoderRefinement.lean"
BEGIN = "-- Begin translated decoder.\n"
END = "-- End translated decoder."
CHALLENGE = "compact_challenge.rs"
POSEIDON = "poseidon.rs"
LIB = "lib.rs"

# Match the whole body before substituting captures. Unrecognized syntax
# requires a new translation and proof review, never a new hash alone.
FUNCTIONS = {
    "new": ("#[must_use] pub const fn new(", "RawTapeRoundV1", """#[must_use]
pub const fn new(ordinal: u8) -> Option<Self> {
    if ordinal >= 1 && ordinal <= 10 {
        Some(Self(ordinal))
    } else {
        None
    }
}"""),
    "extent": ("#[must_use] pub const fn tape_bytes(", "RawTapeRoundV1", """#[must_use]
pub const fn tape_bytes(self) -> usize {
    match self.0 {
        1 => $dummy,
        2 => MAX_RAW_TAPE_BYTES,
        10 => QUERY_RAW_WORDS * 8,
        _ => $scalar,
    }
}"""),
    "zeroed": ("fn zeroed(", "RawTapeV1", """fn zeroed(round: RawTapeRoundV1) -> Result<Self, RawTapeErrorV1> {
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(round.tape_bytes())
        .map_err(|_| RawTapeErrorV1::Allocation)?;
    bytes.resize(round.tape_bytes(), 0);
    Ok(Self { round, bytes })
}"""),
    "from_bytes": ("pub fn from_bytes(", "RawTapeV1", """pub fn from_bytes(round: RawTapeRoundV1, raw: &[u8]) -> Result<Self, RawTapeErrorV1> {
    if raw.len() != round.tape_bytes() {
        return Err(RawTapeErrorV1::Length);
    }
    let mut tape = Self::zeroed(round)?;
    tape.bytes.copy_from_slice(raw);
    Ok(tape)
}"""),
    "derive": ("pub fn derive(", "RawTapeV1", """pub fn derive(
    round: RawTapeRoundV1,
    prefix: &Shake256V1,
    body: &[u8],
) -> Result<Self, RawTapeErrorV1> {
    let mut tape = Self::zeroed(round)?;
    let mut xof = prefix.clone();
    xof.update(body);
    xof.finalize().read(&mut tape.bytes);
    Ok(tape)
}"""),
    "decode": ("pub fn decode(", "RawTapeV1", """pub fn decode(&self) -> Result<RawTapeMessageV1, RawTapeErrorV1> {
    if self.round.0 == 1 {
        return Ok(RawTapeMessageV1::Dummy);
    }
    let mut accepted = self.bytes.as_chunks::<8>().0.iter().filter_map(|bytes| {
        let word = u64::from_le_bytes(*bytes);
        (word $canonical FIELD_MODULUS).then_some(word)
    });
    if self.round.0 == 10 {
        let mut candidates = Zeroizing::new([0_u64; QUERY_CANDIDATES]);
        for word in candidates.iter_mut() {
            *word = accepted.next().ok_or(RawTapeErrorV1::Exhausted)?;
        }
        let mut queries = Vec::new();
        queries
            .try_reserve_exact(QUERY_COUNT)
            .map_err(|_| RawTapeErrorV1::Allocation)?;
        let limit = FIELD_MODULUS - FIELD_MODULUS % LDE_ROWS as u64;
        for candidate in candidates.iter().copied() {
            if candidate $exclude limit {
                continue;
            }
            let position = u32::try_from(candidate % LDE_ROWS as u64)
                .map_err(|_| RawTapeErrorV1::Exhausted)?;
            if let Err(at) = queries.binary_search(&position) {
                queries.insert(at, position);
            }
            if queries.len() $complete QUERY_COUNT {
                return Ok(RawTapeMessageV1::Queries(queries));
            }
        }
        return Err(RawTapeErrorV1::Exhausted);
    }
    let count = if self.round.0 == 2 { CONSTRAINTS } else { 1 };
    let mut fields = Vec::new();
    fields
        .try_reserve_exact(count)
        .map_err(|_| RawTapeErrorV1::Allocation)?;
    for _ in 0..count {
        let mut limbs = Zeroizing::new([0; 4]);
        for limb in limbs.iter_mut() {
            *limb = accepted.next().ok_or(RawTapeErrorV1::Exhausted)?;
        }
        fields.push(*limbs);
    }
    if self.round.0 == 3 && fields[0][1..].iter().all(|&word| word $zero 0) {
        return Err(RawTapeErrorV1::BaseOod);
    }
    Ok(RawTapeMessageV1::Fields(fields))
}"""),
}

RULES = Template("""def extent : Nat → Nat
  | 1 => $dummy
  | 2 => ($constraints * 4 + $fieldslack) * 8
  | 10 => ($quota + $queryslack) * 8
  | _ => $scalar

def accepted (xs : List Nat) := xs.filter (· $canonical $modulus)

def scan (acc : List Nat) : List Nat → Option (List Nat)
  | [] => none
  | c :: cs =>
    if c $exclude $modulus - $modulus % $domain then scan acc cs
    else
      let x := c % $domain
      if x ≥ 2^32 then none
      else
        let next := if x ∈ acc then acc else acc.insertIdx (slot x acc) x
        if next.length $complete $queries then some next else scan next cs

def fields : Nat → List Nat → Option (List (List Nat))
  | 0, _ => some []
  | n+1, xs => do
    let limbs ← pull 4 xs
    let rest ← fields n (xs.drop 4)
    return limbs :: rest

def run (i : Nat) (bytes : List UInt8) : Result :=
  if ¬ (i ≥ 1 ∧ i ≤ 10) then .invalidRound
  else if bytes.length ≠ extent i then .length
  else if i = 1 then .dummy
  else
    let stream := accepted (words bytes)
    if i = 10 then
      ((pull $quota stream).bind (scan [])).elim .exhausted .queries
    else
      match fields (if i = 2 then $constraints else 1) stream with
      | none => .exhausted
      | some out =>
        if i = 3 ∧ (out.headD []).tail.all (· $zero 0) then .baseOod
        else .fields out
""")

CONSTANTS = {
    "queries": ("QUERY_COUNT", "$queries"),
    "quota": ("QUERY_CANDIDATES", "$quota"),
    "query_words": ("QUERY_RAW_WORDS", "QUERY_CANDIDATES + $queryslack"),
    "constraints": ("CONSTRAINTS", "$constraints"),
    "domain": ("LDE_ROWS", "$domain"),
    "max_bytes": ("MAX_RAW_TAPE_BYTES", "(CONSTRAINTS * 4 + $fieldslack) * 8"),
}
OPS = {
    "canonical": {"<": "<", "<=": "≤"},
    "exclude": {">=": "≥", ">": ">"},
    "complete": {"==": "=", ">=": "≥"},
    "zero": {"==": "==", "!=": "!="},
}
NUM = r"(?:0x[0-9A-Fa-f]+(?:_[0-9A-Fa-f]+)*|0|[1-9][0-9]*(?:_[0-9]+)*)"


def sources() -> dict[str, str]:
    """Read the reviewed crate root and the two modules that define the decoder."""
    return {name: (SRC / name).read_text(encoding="utf-8") for name in (LIB, CHALLENGE, POSEIDON)}


def translate(files: dict[str, str]) -> str:
    """Return the Lean subset for exactly the unconditional Rust definitions."""
    actual, patterns, values = {}, {}, {}
    code = {path: _source_code(source) for path, source in files.items()}

    def rule(key: str, source: str, pattern: str) -> None:
        parts = re.split(r"\$([a-z]+)", pattern)
        grammar = []
        for i, part in enumerate(parts):
            if not i % 2:
                grammar.append(_token_pattern(part))
                continue
            kind = "|".join(map(re.escape, OPS[part])) if part in OPS else NUM
            grammar.append(f"(?P<{part}>{kind})")
        match = re.fullmatch(r"\s*".join(grammar), _source_code(source).strip())
        if not match:
            raise ValueError(f"unsupported q77 decoder rule in {key}")
        captures = match.groupdict()
        for name, value in captures.items():
            values[name] = OPS[name][value] if name in OPS else int(value, 0)
        actual[key] = source
        patterns[key] = Template(pattern).substitute(captures)

    def item(key: str, path: str, declaration: str, rest: str = "") -> None:
        hit = _declaration(code[path], declaration, None, path)
        stop = code[path].index(";", hit.end()) + 1
        rule(key, files[path][hit.start():stop], declaration + rest + ";")

    for module in ("compact_challenge", "poseidon"):
        item("mod_" + module, LIB, "pub mod " + module)
    item("modulus", POSEIDON, "const MODULUS: u64 =", "$modulus")
    item("alias", POSEIDON, "pub const FIELD_MODULUS: u64 =", "MODULUS")
    imports = ["use crate::{keccak256::Shake256V1, poseidon::FIELD_MODULUS}",
               "use core::fmt", "use zeroize::{Zeroize, Zeroizing}"]
    for i, declaration in enumerate(imports):
        item("import_" + str(i), CHALLENGE, declaration)
    other = re.finditer(r"\buse\b", code[CHALLENGE])
    if sum(not _scope(code[CHALLENGE], m.start())[0] for m in other) != len(imports):
        raise ValueError("unexpected q77 imports")
    for key, (name, expr) in CONSTANTS.items():
        item(key, CHALLENGE, f"pub const {name}: usize =", expr)
    for key, (start, owner, pattern) in FUNCTIONS.items():
        source = read_body(files[CHALLENGE], code[CHALLENGE], start, owner, CHALLENGE)
        rule(key, source, pattern)
    # Use rustc token trees as a second check (including joint punctuation).
    match_rust_tokens(actual, patterns, ROOT)
    if not (0 < values["domain"] <= 2**32 and 0 < values["modulus"] < 2**64):
        raise ValueError("word or position outside machine range")
    if any(not 0 < n <= 65535 for k, n in values.items()
           if isinstance(n, int) and k not in ("domain", "modulus")):
        raise ValueError("unsupported native decoder extent")
    return RULES.substitute(values)


def check(files: dict[str, str], lean: str) -> None:
    """Require the executable definitions in the proof to match the generated rules."""
    if lean.count(BEGIN) != 1 or lean.count(END) != 1:
        raise ValueError("missing or duplicated decoder translation")
    if lean.split(BEGIN)[1].split(END)[0] != translate(files):
        raise ValueError("q77 Rust translation differs from DecoderRefinement.lean")


def main() -> None:
    """Check the compiled model's source, or print a candidate translation for review."""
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
            print("Matched q77 round, extent, allocation, tape construction and decoding rules.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()

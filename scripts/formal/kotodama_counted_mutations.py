#!/usr/bin/env python3
"""Require proof-local rejection of counted-loop entry, rank and price changes.

After lake build Kotodama, run from formal/lean with
lake env python3 -B ../../scripts/formal/kotodama_counted_mutations.py.
"""

import hashlib
import re

import kotodama_flow_mutations as flow

MODEL = flow.LEAN / "Kotodama/CountedBudget.lean"
MUTATIONS = (
    ("NonzeroStart", "startsZero", "v == 0", "v == 1"),
    (
        "BypassStart",
        "startsZero",
        ".other false :: rest => initialized",
        ".other _ :: rest => initialized",
    ),
    ("LastJumpWins", "joined", "if state.1 then none", "if state.1 then some pc"),
    ("ExtraPreheader", "entryFacts", "min 32 w.head", "min 33 w.head"),
    ("TraceZero", "traced", "if c.src = 0 then none", "if c.src = 1 then none"),
    ("WrongReply", "followsReply", "source cs k = some 10", "source cs k = some 11"),
    ("DoubleAdvance", "delayed", "cs k = r k + 1", "cs k = r k + 2"),
    ("DoubleWrite", "fold", "if done then 0 else 1", "if done then 0 else 2"),
    (
        "SkipSuccessor",
        "recognizedTransition",
        "transition k n i j := by",
        "transition k n i (j + 1) := by",
    ),
    ("ReversedGuard", "advances", "k n 10 ≠ 0", "k n 10 = 0"),
    (
        "FreeSuffix",
        "scannedProgress",
        "(measure t).spend - (measure suffix).spend",
        "(measure t).spend",
    ),
    ("LoseContinuation", "earlyExit", "(price + cost)", "price"),
)


GAS = flow.LEAN.parents[1] / "crates/kotodama_toolchain/src/bin/koto/gas.rs"
COUNTED = GAS.with_suffix("") / "counted.rs"

# Narrow translation over one reviewed source shape. Capture only closed choices
# and canonical unsigned decimal literals. Pin every remaining byte, including
# control flow and the call site, so a new path requires a new review.
_NUMBER = r"(0|[1-9][0-9]{0,2})"
_FIELDS = (
    rf"head\.saturating_sub\({_NUMBER}\)",
    rf"constant\(word, index, ints\) == Some\({_NUMBER}\)",
    r"if (!?)joins\[pc\] \|\|",
    rf"tail < head \+ {_NUMBER}",
    rf"joins\[head \+ {_NUMBER}\.\.=tail\]",
    rf"if !matches!\(index, {_NUMBER}\.\.={_NUMBER} \| {_NUMBER}\.\.={_NUMBER}",
    r"exit (<=|<) tail",
    r"exit (>=|>) words\.len\(\)",
    r"Format::Branch if destination\(pc, current\) (==|!=) Some\(exit\)",
    r"unique_jump\[target\] = \((!?)joins\[target\]\)\.then_some\(pc\)",
    r"joins\[target\] = (true|false);",
    r"if wide::rd\(current\) (==|!=) source",
    rf"if source == {_NUMBER} \{{",
    rf"return source == {_NUMBER}",
    r"current == encode_scall\(SYSCALL_INT_(ADD|SUB)\)",
    rf"at - first >= {_NUMBER}",
    rf"word\(at - 5\) == encode_ri\(ADDI, {_NUMBER}, index, 0\)",
    rf"constant\(word\(at - 4\), {_NUMBER}, ints\) == Some\({_NUMBER}\)",
    rf"word\(at - 3\) == encode_ri\(ADDI, 12, {_NUMBER}, 0\)",
    rf"word\(at - 2\) == encode_ri\(ADDI, 13, {_NUMBER}, 0\)",
    rf"word\(at - 1\) == encode_ri\(ADDI, 14, {_NUMBER}, 0\)",
)
_SHAPE = "ad3b3616b7986d70402791f5bda3bc6e92d3b1cfd8ebb0e7acf3046c888f10ae"
_OPERATORS = {"<=": "≤", "<": "<", ">=": "≥", ">": ">", "==": "=", "!=": "≠"}


def project(counted: str, gas: str) -> str:
    """Project necessary tests for decoded words, including the caller's join fold and increment walk."""
    source = counted + "\0" + gas
    values = []
    for index, pattern in enumerate(_FIELDS):
        matches = list(re.finditer(pattern, source))
        if len(matches) != 1:
            raise ValueError(f"unreviewed counted scan, expected one match of {pattern}")
        match = matches[0]
        values.extend(match.groups())
        source = source[: match.start()] + f"\0{index}\0" + source[match.end() :]
    digest = hashlib.sha256(source.encode()).hexdigest()
    if digest != _SHAPE:
        raise ValueError(f"unreviewed counted scan shape {digest}")
    (
        window, start, stop, span, first, lo, hi, lo2, hi2, left, right, equal, fresh, bit,
        writes, zero, reply, arithmetic, setup, lhs, rhs, unit, arg12, arg13, mode,
    ) = values
    operation = {"ADD": "intAdd", "SUB": "intSub"}[arithmetic]
    return f"""def rustInit (rows : List Before) : Bool :=
  match rows.find? (fun row => match row with
      | .other join => {stop}join
      | _ => true) with
  | some (.literal n) => n == {start}
  | _ => false

def rustRecord (state : Bool × Option Nat) (pc : Nat) : Bool × Option Nat :=
  ({bit}, if {fresh}state.1 then some pc else none)

def scanned (edges : Edges) (pc : Nat) : Bool × Option Nat :=
  (edges pc).2.foldl rustRecord ((edges pc).1, none)

def rustScan (w : Loop) (k : Nat) (pre : List Before) (edges : Edges) : Prop :=
  ¬ (w.tail ≥ w.size ∨ w.tail < w.head + {span}) ∧
  (∀ i, w.head + {first} ≤ i → i ≤ w.tail → (scanned edges i).1 ≠ true) ∧
  (({lo} ≤ k ∧ k ≤ {hi}) ∨ ({lo2} ≤ k ∧ k ≤ {hi2})) ∧
  rustInit (pre.take {window}) = true ∧
  ¬ (w.dst {_OPERATORS[left]} w.tail ∨ w.dst {_OPERATORS[right]} w.size) ∧
  (∀ row ∈ w.body, ∀ dest, row.branch = some dest → dest {_OPERATORS[equal]} w.dst) ∧
  (scanned edges w.head).2 = some w.tail

def rustCopy : Option Nat → Moves.Copy → Option Nat
  | none, _ => none
  | some reg, move =>
    if move.dst {_OPERATORS[writes]} reg then
      if move.src = {zero} then none else some move.src
    else some reg

def rustIncrement (k : Nat) (copies : List Moves.Copy) (offset : Nat)
    (word : Nat → SetupWord) : Prop :=
  copies.foldl rustCopy (some k) = some {reply} ∧
  word 0 = .{operation} ∧ offset ≥ {setup} ∧
  word 5 = .copy {lhs} k ∧ word 4 = .literal {rhs} {unit} ∧
  word 3 = .copy 12 {arg12} ∧ word 2 = .copy 13 {arg13} ∧ word 1 = .copy 14 {mode}
"""


# Mutate the Rust operands in memory, then retranslate. No mutation is allowed
# to pass by merely failing the shape check or changing an unrelated theorem.
_SCAN_EDITS = (
    ("StaleStart", "initScan", "ints) == Some(0)", "ints) == Some(1)"),
    ("InvertPreheaderJoin", "initScan", "if joins[pc]", "if !joins[pc]"),
    ("OverwriteHeader", "recordScan", "(!joins[target])", "(joins[target])"),
    ("ForgetTarget", "recordScan", "joins[target] = true;", "joins[target] = false;"),
    ("ExtendSearch", "recognized", "saturating_sub(32)", "saturating_sub(33)"),
    ("ShortIteration", "recognized", "tail < head + 11", "tail < head + 10"),
    ("SkipFirstTarget", "recognized", "joins[head + 1..=tail]", "joins[head + 2..=tail]"),
    ("ClobberedIndex", "recognized", "!matches!(index, 2..=9", "!matches!(index, 2..=10"),
    ("BreakAtTail", "recognized", "exit <= tail", "exit < tail"),
    ("ExitPastImage", "recognized", "exit >= words.len()", "exit > words.len()"),
    (
        "DifferentBreak",
        "recognized",
        "destination(pc, current) == Some(exit)",
        "destination(pc, current) != Some(exit)",
    ),
    ("SkipCopy", "traceScan", "if wide::rd(current) == source", "if wide::rd(current) != source"),
    ("SkipZero", "traceScan", "if source == 0", "if source == 1"),
    ("ReadStatus", "recognizedIncrement", "return source == 10", "return source == 11"),
    (
        "Subtract",
        "recognizedIncrement",
        "current == encode_scall(SYSCALL_INT_ADD)",
        "current == encode_scall(SYSCALL_INT_SUB)",
    ),
    ("EnterSetup", "recognizedIncrement", "at - first >= 5", "at - first >= 4"),
    (
        "WriteTemporary",
        "recognizedIncrement",
        "word(at - 5) == encode_ri(ADDI, 10,",
        "word(at - 5) == encode_ri(ADDI, 9,",
    ),
    ("DifferentOperand", "recognizedIncrement", "word(at - 4), 11, ints", "word(at - 4), 12, ints"),
    (
        "AdvanceTwo",
        "recognizedIncrement",
        "word(at - 4), 11, ints) == Some(1)",
        "word(at - 4), 11, ints) == Some(2)",
    ),
    (
        "UnclearedInput",
        "recognizedIncrement",
        "word(at - 3) == encode_ri(ADDI, 12, 0,",
        "word(at - 3) == encode_ri(ADDI, 12, 1,",
    ),
    (
        "UnclearedScale",
        "recognizedIncrement",
        "word(at - 2) == encode_ri(ADDI, 13, 0,",
        "word(at - 2) == encode_ri(ADDI, 13, 1,",
    ),
    (
        "Nontrapping",
        "recognizedIncrement",
        "word(at - 1) == encode_ri(ADDI, 14, 0,",
        "word(at - 1) == encode_ri(ADDI, 14, 1,",
    ),
)


def source_cases() -> tuple[tuple[str, str, str, str], ...]:
    """Reject Rust or Lean drift before replaying the proof-local controls."""
    counted, gas = COUNTED.read_bytes().decode(), GAS.read_bytes().decode()
    original = project(counted, gas)
    if MODEL.read_text(encoding="utf-8").count(original) != 1:
        raise ValueError("stale projection of the Rust counted-loop scan")
    cases = []
    for name, theorem, old, new in _SCAN_EDITS:
        if old in gas:
            variant = project(counted, flow.mutate(gas, old, new))
        else:
            variant = project(flow.mutate(counted, old, new), gas)
        cases.append((name, theorem, original, variant))
    return tuple(cases)


def check() -> None:
    """Check the baseline and require each edit to fail its named proof."""
    flow.check_model(MODEL, MUTATIONS + source_cases())


if __name__ == "__main__":
    check()

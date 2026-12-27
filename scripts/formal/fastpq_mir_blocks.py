"""Read the result registers of q77 normal MIR for the Lean translator.

The parent checker authenticates all instructions and constant operands.
Keep original basic block numbers through return, including normal drops.
A call name gives the interpretation of a result register, never the
successor to take. The three-way Norito error match has one extra node.
"""

from __future__ import annotations

import re
from pathlib import Path

from sumeragi_reducer_mir import Unsupported

TARGET = Path(__file__).resolve().parents[2] / "formal/lean/Fastpq/Security/MirBlocks.lean"
CALLS = {
    "frame": {1: "enter"},
    "committed": {0: "callbackBody"},
    "body": {0: "policy", 4: "decoder", 8: "decoded"},
    "decode": {1: "size", 7: "canonical", 10: "count", 20: "shape"},
    "decoded": {0: "binding", 5: "bound"},
    "bound": {3: "first", 8: "dummy", 16: "row", 20: "alpha", 26: "quotient", 30: "z",
              40: "answers", 44: "lambda", 61: "root", 65: "beta", 73: "last", 77: "challenge",
              89: "plans", 92: "geometry", 102: "ood", 105: "authenticate", 111: "chains"},
    "canonical": {1: "slot", 5: "value"},
    "slot": {0: "header", 7: "outer"},
    "scope": {0: "inner"},
    "scoped": {2: "payload", 9: "populated", 14: "reencode"},
    "field": {0: "plain", 7: "typed"},
    "header": {0: "read", 4: "compression", 7: "flags"},
    "payload": {1: "plain"},
    "plain": {0: "compression", 4: "schema", 11: "archive"},
    "archive": {1: "verified", 9: "archiveLimit"},
    "checksum": {0: "slice", 5: "length", 9: "padding", 13: "crc"},
    "reencode": {1: "finish"},
}


def switch(owner, pc, ops, graph):
    """Read branch operands, preserving discriminant polarity and register numbers."""
    match = re.fullmatch(r"switchInt\((?:move|copy) (_\d+)\) -> \[(.*)\];", ops[-1])
    if not match:
        raise Unsupported("unrecognized switch")
    src, arms = match.groups()
    targets = {a: b[2:] for a, b in (part.split(": ") for part in arms.split(", "))}
    if len(targets) != len(arms.split(", ")) or "otherwise" not in targets:
        raise Unsupported("ambiguous switch")
    if owner == "scoped" and pc == 5 and set(targets) == {"4", "20", "otherwise"}:
        return f".compare .badCompression {targets['4']} 256", [
            f"  | 256 => .compare .badEncoding {targets['20']} {targets['otherwise']}"]
    if owner == "bound" and pc in (83, 85, 86) and set(targets) == {"2", "otherwise"}:
        if ops[-2] != f"{src} = discriminant(_125);":
            raise Unsupported("unrecognized final message")
        return f".compare .queries {targets['2']} {targets['otherwise']}", []
    yes = targets["0"]
    if set(targets) == {"0", "1", "otherwise"}:
        if graph["bb" + targets["otherwise"]] != ["unreachable;"]:
            raise Unsupported("reachable default discriminant")
        no = targets["1"]
        register = re.fullmatch(src + r" = discriminant\(_(\d+)\);", ops[-2])
        if not register:
            raise Unsupported("missing discriminant register")
        if (owner, pc) == ("archive", 5):
            return f".compare .standard {yes} {no}", []
        return f".switch {register[1]} {yes} {no}", []
    if set(targets) != {"0", "otherwise"}:
        raise Unsupported("unexpected binary switch")
    no = targets["otherwise"]
    test = {("scoped", 10): "badTag", ("scoped", 24): "dropped",
            ("archive", 7): "explicitLimit"}.get((owner, pc))
    if test:
        return f".compare .{test} {yes} {no}", []
    if owner in ("decode", "checksum"):
        comparison = re.fullmatch(src + r" = Ne\(move _(\d+), .+\);", ops[-2])
        if not comparison:
            raise Unsupported("missing equality operand")
        src = "_" + comparison[1]
    return f".switch {src[1:]} {yes} {no}", []


def instruction(owner, pc, ops, graph):
    """Expose calls, relays and writes to the return register, retaining normal successors."""
    term = ops[-1]
    if term.startswith("switchInt"):
        return switch(owner, pc, ops, graph)
    if term == "unreachable;":
        return ".invalid", []
    if term == "return;":
        if ops == ["_0 = move _4;", "return;"] and owner == "committed":
            return ".relay 4 0 256", ["  | 256 => .ret"]
        if len(ops) != 1 and ops != ["_8 = const false;", "return;"]:
            raise Unsupported("unexpected statements before return")
        return ".ret", []
    edge = re.search(r" -> (?:\[(?:return|success): )?bb(\d+)[,;]", term)
    if not edge:
        raise Unsupported("missing normal edge")
    dest = edge[1]
    site = CALLS[owner].get(pc)
    if site:
        out = re.match(r"_(\d+) = ", term)
        if not out:
            raise Unsupported("missing result")
        return f".call .{site} {out[1]} {dest}", []
    if owner == "committed" and pc == 1:
        borrow = re.fullmatch(r"(_\d+) = &_(\d+);", ops[-2])
        dst = re.match(r"_(\d+) = ", term)
        if not borrow or not dst or f"::as_ref(move {borrow[1]})" not in term:
            raise Unsupported("missing observer borrow")
        return f".relay {borrow[2]} {dst[1]} {dest}", []
    if owner == "committed" and pc == 2:
        work = re.match(r"_(\d+) = .*::map::<.*>\(move _(\d+), VerifiedDeepProof::work\)", term)
        if not work:
            raise Unsupported("missing observer projection")
        return f".relay {work[2]} {work[1]} {dest}", []
    if " as Iterator>::next(" in term:
        return f".next {term[1:term.index(' ')]} {dest}", []
    if " as Try>::branch(" in term or "::map_err::<" in term or "::ok_or::<" in term:
        transfer = re.match(r"_(\d+) = .*\((?:move|copy) _(\d+)[,)]", term)
        if not transfer:
            raise Unsupported("missing result transfer")
        return f".relay {transfer[2]} {transfer[1]} {dest}", []
    if "::is_err(" in term:
        borrow = re.fullmatch(r"(_\d+) = &_(\d+);", ops[-2])
        if not borrow or f"::is_err(move {borrow[1]})" not in term:
            raise Unsupported("missing result borrow")
        return f".relay {borrow[2]} {term[1:term.index(' ')]} {dest}", []
    for op in ops:
        if op.startswith("_0 = "):
            if "::Ok(" in op:
                return f".write true {dest}", []
            if "::Err(" in op or "::from_residual(" in op:
                return f".write false {dest}", []
            raise Unsupported("unclassified return write")
    return f".jump {dest}", []


def render(graphs):
    """Generate the input to MirTranslation.lower with no decisions folded."""
    lines = ["import Fastpq.Security.MirTranslation", "",
             "/-! Normal control registers from rustc. Regenerate via fastpq_mir_blocks.render",
             "after reviewing the full instruction pins in fastpq_verifier_mir.py. -/", "",
             "-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(",
             "-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {",
             "-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<", "",
             "namespace Fastpq.Security.MirTranslation.Blocks", ""]
    for owner in CALLS:
        graph = graphs[owner]
        seen = set()
        extra = []
        lines.append(f"def {owner}Code : Code")
        for label, ops in graph.items():
            pc = int(label[2:])
            if pc >= 256:
                raise Unsupported("block in reserved range")
            if pc in CALLS[owner]:
                seen.add(pc)
            block, suffix = instruction(owner, pc, ops, graph)
            lines.append(f"  | {pc} => {block}")
            extra.extend(suffix)
        if seen != CALLS[owner].keys():
            raise Unsupported("missing call register")
        lines.extend(extra + ["  | _ => .invalid", ""])
    return "\n".join(lines + ["end Fastpq.Security.MirTranslation.Blocks", ""])


def check(graphs):
    """Fail on unreviewed changes to the input of the Lean compiler."""
    if render(graphs) != TARGET.read_text(encoding="utf-8"):
        raise Unsupported("the Lean MIR registers differ from the reviewed compiler output")
    print(f"Matched {len(CALLS)} register programs and {sum(len(graphs[k]) for k in CALLS)} normal MIR blocks.")

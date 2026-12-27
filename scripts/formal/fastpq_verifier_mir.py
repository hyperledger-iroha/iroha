#!/usr/bin/env python3
"""Check the q77 verifier's normal-return projection against rustc MIR.

The compiler emits both libraries using the pinned development profile
without test configuration. Each reviewed function must have the same normal basic
blocks, including operands, branch destinations and result writes. The
projection retains fallible calls and the observer boundary. Lean parses the captured
normal instructions, checks the guard tables and lowers the resulting register
programs through normal return. Transcript,
opening and resource models have separate proofs or replays. This script
checks compiler output and the translation inputs, not native instructions.
"""

from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib

from isi_catalog import ROOT
import fastpq_mir_blocks
import fastpq_mir_extract
from sumeragi_reducer_mir import Unsupported, blocks

LEAN = ROOT / "formal/lean/Fastpq/Security/CompiledVerifier.lean"


def emit(path: Path, *, codec: bool = False) -> None:
    """Compile the default FASTPQ library or its Norito feature set."""
    version = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    if version != "1.99.1":
        raise Unsupported("review the MIR grammar for the new compiler")
    package = (["norito", "--no-default-features", "--features", "base-codec,json,simd-accel"]
               if codec else ["fastpq_prover"])
    subprocess.run(
        ["cargo", f"+{version}", "rustc", "--locked", "-p", *package,
         "--lib", "--profile", "dev", "--", "-Copt-level=0", "-Cdebug-assertions=yes",
         "-Coverflow-checks=yes", "-Cpanic=unwind", "--emit=mir=" + str(path.resolve())],
        cwd=ROOT, env={**os.environ, "CARGO_ENCODED_RUSTFLAGS": ""}, check=True,
    )


def item(mir: str, pattern: str) -> str:
    """Require exactly one compiler owner with this name and parameter list."""
    matches = list(re.finditer("^fn " + pattern + r" \{$", mir, re.M))
    if len(matches) != 1:
        raise Unsupported(f"expected one MIR item for {pattern}, found {len(matches)}")
    end = mir.find("\n}", matches[0].end())
    if end == -1:
        raise Unsupported("unterminated MIR body")
    return mir[matches[0].start():end + 2]


def instructions(body: str) -> str:
    """Keep operands, basic block numbers and targets, but ignore source spans."""
    text = [body.splitlines()[0]]
    for label, ops in blocks(body).items():
        text.extend([label, *ops])
    return re.sub(r":\d+:\d+: \d+:\d+", ":<span>", "\n".join(text))


def normal_edges(lines: list[str]) -> list[str]:
    """Read successors, excluding unwind edges, from a rustc terminator."""
    term = lines[-1]
    if term in ("return;", "unreachable;"):
        return []
    before = term.split(", unwind", 1)[0]
    if " -> " not in before:
        raise Unsupported("unsupported terminator " + term)
    edges = re.findall(r"\bbb\d+\b", before.rsplit(" -> ", 1)[1])
    if not edges:
        raise Unsupported("missing normal edge " + term)
    return edges


def on_path(graph: dict[str, list[str]], start: str, end: str) -> bool:
    """Reachability in the normal-return graph, including cyclic FRI code."""
    pending = [start]
    seen = set()
    while pending:
        label = pending.pop()
        if label == end:
            return True
        if label not in seen:
            seen.add(label)
            pending.extend(normal_edges(graph[label]))
    return False


def unique(graph: dict[str, list[str]], pattern: str) -> str:
    """Locate one instruction, rejecting missing or ambiguous ownership."""
    hits = [label for label, ops in graph.items() for op in ops if re.search(pattern, op)]
    if len(hits) != 1:
        raise Unsupported(f"expected one {pattern}, found {hits}")
    return hits[0]


def require_order(graph: dict[str, list[str]], sequence: list[str]) -> None:
    """Each point must dominate the next on normal paths from bb0."""
    for first, second in zip(sequence, sequence[1:]):
        if first == second or not on_path(graph, first, second):
            raise Unsupported(f"cannot reach {second} after {first}")
        pruned = {**graph, first: ["return;"]}
        if on_path(pruned, "bb0", second):
            raise Unsupported(f"{second} can bypass {first}")


def residual(graph: dict[str, list[str]], label: str, success: str) -> None:
    """The successful edge must reach the next check. A residual must not."""
    seen = {label}
    edge = normal_edges(graph[label])
    while len(edge) == 1 and " as Try>::branch(" not in graph[edge[0]][-1]:
        label = edge[0]
        if label in seen:
            raise Unsupported("cycle before result dispatch")
        seen.add(label)
        if not any("map_err" in instruction for instruction in graph[label]):
            raise Unsupported(f"unexpected instruction between check and ? in {label}")
        edge = normal_edges(graph[label])
    if len(edge) != 1:
        raise Unsupported("missing Try::branch")
    target = graph[edge[0]]
    source = re.match(r"(_\d+) = ", graph[label][-1])
    if not source or not re.search(r" as Try>::branch\((?:move|copy) " + source[1] + r"\)", target[-1]):
        raise Unsupported("Try must consume this result")
    branches = normal_edges(target)
    if len(branches) != 1:
        raise Unsupported("unexpected branch dispatch")
    switch = graph[branches[0]]
    split = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[0: (bb\d+), 1: (bb\d+), otherwise: (bb\d+)\];",
                         switch[-1])
    if not split or graph[split[4]] != ["unreachable;"]:
        raise Unsupported("unexpected result discriminant")
    branch = re.match(r"(_\d+) = ", target[-1])
    if not branch or switch[:-1] != [f"{split[1]} = discriminant({branch[1]});"]:
        raise Unsupported("branch does not test this result")
    if not on_path(graph, split[2], success) or on_path(graph, split[3], success):
        raise Unsupported(f"wrong success edge in {branches[0]}")
    if not any(op.startswith("_0 = ") and "::from_residual(" in op for op in graph[split[3]]):
        raise Unsupported(f"missing rejection in {split[3]}")


Graph = dict[str, list[str]]

# These gates have different inputs and error types. The Lean projection
# forgets the error payload, but preserves which suffix a failed gate skips.
CHECKS = {
    "plans_for": "plans",
    "DeepGeometry::new": "geometry",
    "check_ood": "ood",
    "authenticate": "authenticate",
    "check_chains": "chains",
}


def post_checks(graph: Graph, output: str) -> list[str]:
    """Read the order from dominance, independent of textual block order."""
    gates = {unique(graph, r"\b" + name + r"\("): field for name, field in CHECKS.items()}
    if len(gates) != len(CHECKS):
        raise Unsupported("two checks share a terminator")
    order = sorted(gates, key=lambda node: sum(on_path(graph, start, node) for start in gates))
    require_order(graph, order + [output])
    for node, successor in zip(order, order[1:] + [output]):
        residual(graph, node, successor)
    return [gates[node] for node in order]


def flow(graph: Graph, entry: str, dispatch: dict[str, str]) -> str:
    """Retain every normal successor from entry up to the first result write."""
    pending = [entry]
    code = {}
    seen = set()
    while pending:
        node = pending.pop()
        if node in code:
            continue
        ops = graph[node]
        result = [op for op in ops if op.startswith("_0 = ")]
        if result:
            if len(result) != 1:
                raise Unsupported("ambiguous result assignment")
            if "::Ok(" in result[0]:
                code[node] = ".done true"
            elif "::from_residual(" in result[0] or "::Err(" in result[0]:
                code[node] = ".done false"
            else:
                raise Unsupported(f"unexpected result write at {node}")
            continue
        edges = normal_edges(ops)
        if node in dispatch:
            seen.add(node)
            if len(edges) == 3 and graph[edges[-1]] == ["unreachable;"]:
                edges.pop()
            if len(edges) != 2 or not ops[-1].startswith("switchInt("):
                raise Unsupported(f"unexpected switch at {node}")
            code[node] = f".test {dispatch[node]} {edges[0][2:]} {edges[1][2:]}"
        elif len(edges) == 1:
            code[node] = f".jump {edges[0][2:]}"
        else:
            raise Unsupported(f"unclassified branch in {node}")
        pending.extend(edges)
    if seen != dispatch.keys():
        raise Unsupported("unreachable gate")
    return "\n".join(f"  | {k[2:]} => {code[k]}" for k in sorted(code, key=lambda label: int(label[2:])))


def result_switch(graph: Graph, call: str) -> str:
    """The source call's Result discriminant selects the following two edges."""
    first = normal_edges(graph[call])
    if len(first) != 1 or " as Try>::branch(" not in graph[first[0]][-1]:
        raise Unsupported("expected a fallible call")
    second = normal_edges(graph[first[0]])
    if len(second) != 1:
        raise Unsupported("expected a Result discriminant")
    return second[0]


def byte_flow(graph: Graph) -> str:
    """Project the size, canonical decode, row-count and shape branches."""
    checked_decode(graph)
    return flow(graph, "bb0", {
        result_switch(graph, unique(graph, r"\blimit\(")): "size",
        result_switch(graph, unique(graph, r"decode_canonical_with_limits::<")): "decoded",
        unique(graph, r" = Ne\(.*QUERY_COUNT\)"): "count",
        result_switch(graph, unique(graph, r"\bpreflight\(")): "plans",
    })


def query_flow(graph: Graph) -> tuple[str, int]:
    """Translate the five final gates and all intervening normal jumps."""
    fields = verified_root(graph)
    if fields != list(CHECKS.values()):
        raise Unsupported("unexpected order of checks")
    gates = {unique(graph, r"\b" + name + r"\("): "c." + field for name, field in CHECKS.items()}
    dispatch = {result_switch(graph, node): field for node, field in gates.items()}
    start = next(iter(gates))
    return flow(graph, start, dispatch), int(start[2:])


def project(decode: str, post: str, start: int, rows: int, cap: int, maximum: int) -> str:
    """Interpret the checked call sites with the Lean library specifications."""
    return f"""def byteBlocks (size decoded count plans : Bool) : Nat → Edge
{decode}
  | _ => .invalid

def queryBlocks (c : Checks) : Nat → Edge
{post}
  | _ => .invalid

def afterQueries (c : Checks) : Bool :=
  execute (queryBlocks c) 40 {start} == some true

def verifyBound (d : DeepProof) : Option (Nat × Receipt) := do
  let x := ByteVerifier.load r d
  let q ← VerifierTrace.transcript x log
  let c ← VerifierDecision.post v pub x log q
  if afterQueries c then some (d.rowRoot,q) else none

def verifyDecoded (d : DeepProof) : Option (Nat × Receipt) :=
  if VerifierPolicy.envelope r.relation then verifyBound v pub r log d else none

def candidate : Option DeepProof := do
  if r.charge ≤ min r.remaining (min r.policy.allocation {cap}) then
    let bs := r.bytes.drop 40
    if r.bytes = NoritoProof.frame bs then
      let d ← NoritoProof.payload.finish bs
      if NoritoProof.limits r.policy.proof d && decide (r.bytes = NoritoProof.encode d)
        then some d else none
    else none
  else none

def decode : Option DeepProof :=
  let d := candidate r
  let blocks := byteBlocks (decide (r.bytes.length ≤ min r.policy.proof {maximum}))
    d.isSome (d.any fun p => p.rows.length == {rows}) (d.any ProofArrays.preflight)
  if execute blocks 32 0 = some true then d else none

def body : Option (Nat × Receipt) := do
  if VerifierPolicy.preflight 64 r.relation r.policy r.bytes.length then
    let d ← decode r
    verifyDecoded v pub r log d
  else none

def verifyCommitted {{σ : Type}} (callback : VerifierReport.Event → σ) :=
  let result := body v pub r log
  VerifierReport.notify v pub r log callback result
"""


def compare(projection: str, source: str) -> None:
    """Require one delimited generated region, byte for byte."""
    begin, end = "-- Begin projected MIR.\n", "-- End projected MIR.\n"
    if source.count(begin) != 1 or source.count(end) != 1 or begin + projection + end not in source:
        raise Unsupported("MIR projection differs from CompiledVerifier.lean")


def calls(graph: Graph, *patterns: str) -> list[str]:
    """Check dominance at the boundary of each projected function."""
    sequence = [unique(graph, pattern) for pattern in patterns]
    require_order(graph, sequence)
    return sequence


def observer(graph: Graph) -> None:
    """The original result is borrowed for the callback and moved into _0."""
    origin, borrowed, _, _, _, returned = calls(
        graph, r" as Fn(?:Once)?<\(\)>>::call(?:_once)?\(", r"::as_ref\(",
        r"::map::<", r"::map_err::<", r"\bobserve_verification::<", r"^_0 = move _\d+;",
    )
    source = re.match(r"(_\d+) = ", graph[origin][-1])
    if not source or graph[returned] != [f"_0 = move {source[1]};", "return;"]:
        raise Unsupported("observer path must return the original verifier result")
    borrow = re.search(r"::as_ref\((?:copy|move) (_\d+)\)", graph[borrowed][-1])
    if not borrow or f"{borrow[1]} = &{source[1]};" not in graph[borrowed]:
        raise Unsupported("observer must borrow the original result")


def report(graph: Graph) -> None:
    """Both public events go to the registered observer, including failure."""
    events = [unique(graph, r"Event::<'_>::" + name + r" \{") for name in ("Completed", "Rejected")]
    notify = [label for label, ops in graph.items() if "notify_registered(" in ops[-1]]
    if len(notify) != 2 or any(sum(on_path(graph, e, n) for n in notify) != 1 for e in events):
        raise Unsupported("unexpected observer notification")
    if any(sum(on_path(graph, e, n) for e in events) != 1 for n in notify):
        raise Unsupported("overlapping observer branches")


def wrappers(graphs: dict[str, Graph]) -> None:
    """Check the fallible preflight, canonical decoder and context dispatch."""
    calls(graphs["frame"], r"::for_segment\(", r"^_0 = .*\bverify_committed::<")
    graph = graphs["body"]
    admission, decode, verify = calls(
        graph, r"\bpreflight::<", r"DecodedProof::decode\(", r"^_0 = .*\bverify_decoded::<",
    )
    residual(graph, admission, decode)
    residual(graph, decode, verify)
    graph = graphs["decoded"]
    binding, bound = calls(graph, r"Context::for_relation::<", r"^_0 = .*\bverify_bound::<")
    residual(graph, binding, bound)
    relation = graphs["binding"]
    guard, view, _, _, _ = calls(relation, r"::preflight_relation::<", r"SealedView.*::new\(",
                                 r"::schema\(", r"::statement_bytes\(", r"::with_identity\(")
    residual(relation, guard, view)
    plans = graphs["plans"]
    _, checked, released = calls(plans, r"::queried_indices\(", r"exact_indices::<", r"::Ok\(")
    residual(plans, checked, released)
    calls(graphs["indices"], r"as Iterator>::map::<", r"as Iterator>::eq::<", r"::Ok\(")
    if graphs["position"]["bb0"] != ["_3 = copy ((*_2).0: u32);",
                                     "_0 = move _3 as usize (IntToInt);", "return;"]:
        raise Unsupported("wrong field for proof row index")
    if graphs["proof"]["bb0"] != ["_0 = &((*_1).0: backend::deep_proof::DeepProof);", "return;"]:
        raise Unsupported("wrong field for proof reference")
    observer(graphs["committed"])
    report(graphs["observer"])
    calls(graphs["notify"], r"registered_observer\(", r" = notify\(")


def codec_path(graphs: dict[str, Graph]) -> None:
    """Follow the generic Norito wrappers as far as the typed field decoder."""
    entry = graphs["canonical"]
    _, decode, release = calls(entry, r"TypedFieldSlot.*::new\(",
                               r"decode_canonical_with_limits_into_slot::<", r"::into_value\(")
    residual(entry, decode, release)
    setup = graphs["slot"]
    header, defaults, _ = calls(setup, r"checked_canonical_header\(", r"canonical_decode_limits\(",
                                r"decode_canonical_with_scopes_into_slot::<")
    residual(setup, header, defaults)
    read, flags = calls(graphs["header"], r"Header::read::<", r"validate_header_flags\(")
    residual(graphs["header"], read, flags)
    calls(graphs["scope"], r"^_0 = CanonicalDecodeScope.*::with::<", "^return;")
    plain = graphs["plain"]
    compression, schema, exact = calls(plain, r"::require_uncompressed\(", r"::check_schema::<",
                                       r"::exact_payload\(")
    residual(plain, compression, schema)
    residual(plain, schema, exact)
    archive = graphs["archive"]
    verified, ceiling = calls(archive, r"::verified_payload\(", r"check_validated_archive_limit\(")
    residual(archive, verified, ceiling)
    proof = graphs["checksum"]
    length, padding, crc, okay = calls(proof, r"len_u64_to_usize\(", r"payload_without_leading_padding\(",
                                      r" = crc64\(", r"::Ok\(")
    residual(proof, length, padding)
    residual(proof, padding, crc)
    test = normal_edges(proof[crc])
    if len(test) != 1 or normal_edges(proof[test[0]]) != [okay, unique(proof, "ChecksumMismatch")]:
        raise Unsupported("checksum mismatch must reject the frame")
    calls(graphs["payload"], r"prepare_header_decode\(", r"::plain_payload::<")
    inner = graphs["field"]
    data, field = calls(inner, r"checked_uncompressed_payload::<", r"decode_field_canonical_into_slot::<")
    residual(inner, data, field)
    outer = graphs["scoped"]
    _, value, check = calls(outer, r"CanonicalDecodeScope.*::with::<", r"::value\(",
                            r"verify_exact_frame_with_layout_code::<")
    residual(outer, value, check)
    calls(graphs["exact"], r"::mismatched\(", r"::is_complete\(", r"::Ok\(")
    calls(graphs["reencode"], r"compare_typed_frame::<", r"::finish_exact\(")


def limits(prover: str, graphs: dict[str, Graph]) -> tuple[int, int, int]:
    """Resolve rustc's retained constant references for rows and charged bytes."""
    literal = re.findall(r"^const deep_geometry::QUERY_COUNT: usize = const (\d+)_usize;", prover, re.M)
    if len(literal) != 1:
        raise Unsupported("unresolved verifier query count")
    amount = re.search(r"^const (?:\w+::)*MAX_ALLOCATION_CHARGES: usize = \{.*?^\}", prover, re.M | re.S)
    if not amount:
        raise Unsupported("unresolved allocation ceiling")
    factors = re.findall(r"MulWithOverflow\((?:const (\d+)_usize|copy _\d+), const (\d+)_usize\)",
                         amount[0])
    if len(factors) != 2 or not factors[0][0] or factors[1][0]:
        raise Unsupported("unexpected allocation ceiling")
    calls(graphs["limits"], r"::min\(.*MAX_ALLOCATION_CHARGES\)", r"DecodeLimits::new\(")
    a, b = factors
    size = re.findall(r"^const MAX_FRAME_BYTES: usize = const (\d+)_usize;", prover, re.M)
    if len(size) != 1:
        raise Unsupported("unresolved frame byte ceiling")
    for name, expected in (("MAX_SEQUENCE_ELEMENTS", 1283), ("MAX_TOTAL_ELEMENTS", 6182),
                           ("deep_proof::MAX_DECODE_DEPTH", 16)):
        if re.findall(r"^const " + name + r": usize = const (\d+)_usize;", prover, re.M) != [str(expected)]:
            raise Unsupported(f"review {name} before changing the decode budget")
    return int(literal[0]), int(a[0]) * int(a[1]) * int(b[1]), int(size[0])


def checked_decode(graph: Graph) -> None:
    """The canonical value must pass both row-count and shape checks."""
    limit, budget, decode, rows, shape, output = calls(
        graph, r"\blimit\(", r"decode_limits_with_allocation\(",
        r"decode_canonical_with_limits::<", r" = Ne\(.*QUERY_COUNT\)",
        r"\bpreflight\(", r" = DecodedProof \{ proof:",
    )
    residual(graph, limit, budget)
    residual(graph, decode, rows)
    residual(graph, shape, output)
    test = re.fullmatch(r"switchInt\(move (_\d+)\) -> \[0: (bb\d+), otherwise: (bb\d+)\];",
                        graph[rows][-1])
    if not test or not graph[rows][-2].startswith(test[1] + " = Ne("):
        raise Unsupported("unexpected query-count branch")
    if not on_path(graph, test[2], shape) or on_path(graph, test[3], shape):
        raise Unsupported("wrong query-count branch")


def verified_root(graph: Graph) -> list[str]:
    """Use the row commitment read from the borrowed decoded proof."""
    read, transcript, plans, verified = calls(
        graph, r"DecodedProof::proof\(", r"Transcript::new\(", r"::plans_for\(",
        r" = VerifiedDeepProof \{ row_root:",
    )
    register = graph[read][-1].split(" = ")[0]
    aggregate = next(op for op in graph[verified] if " = VerifiedDeepProof {" in op)
    source = re.search(r"row_root: (?:copy|move) (_\d+),", aggregate)
    if not source or not any(op.startswith(f"{source[1]} = copy ((*{register}).0:")
                             for op in graph[verified]):
        raise Unsupported("row root does not come from the decoded proof")
    challenges = [label for label, ops in graph.items() if "::challenge(" in ops[-1]]
    if len(challenges) != 2:
        raise Unsupported("missing transcript challenge")
    for label in challenges:
        require_order(graph, [transcript, label, plans])
    return post_checks(graph, verified)


# Each name must resolve exactly once. Impl locations are source spans,
# never identifiers for a proof obligation.
PROVER = {
    "frame": r"compact_public_api::<impl [^\n]*>::verify_frame_committed",
    "admission": "deep_engine::preflight",
    "binding": r"deep_binding::<impl [^\n]*>::for_relation",
    "position": r"deep_proof::<impl [^\n]*>::decode::\{closure#0\}",
    "shape": "deep_proof::preflight",
    "proof": r"deep_proof::<impl [^\n]*>::proof",
    "plans": r"deep_proof::<impl [^\n]*>::plans_for",
    "indices": "exact_indices",
    "ood": r"deep_geometry::<impl [^\n]*>::check_ood",
    "authenticate": "authenticate",
    "chains": "check_chains",
    "notify": "notify_registered",
    "body": r"verify_committed::\{closure#0\}",
    "committed": r"verify_committed",
    "decoded": r"verify_decoded",
    "bound": r"deep_engine::verify_bound",
    "decode": r"[^\n]*deep_proof\.rs:[^\n]*>::decode",
    "limits": r"(?:\w+::)*decode_limits_with_allocation",
    "observer": r"(?:\w+::)*observe_verification",
}
CODEC = {
    "header_read": r"core::<impl [^\n]*>::read(?=\(_1: impl Read\) -> std::result::Result<core::Header,)",
    "plain": r"core::<impl [^\n]*>::plain_payload",
    "archive": r"core::<impl [^\n]*>::exact_payload",
    "checksum": r"core::<impl [^\n]*>::verified_payload",
    "layout": r"core::<impl [^\n]*>::from_header(?=\(_1: u8, _2: u8\) -> std::result::Result<WireLayout,)",
    "compression": r"core::<impl [^\n]*>::require_uncompressed",
    "schema": r"core::<impl [^\n]*>::check_schema",
    "exact": r"encode_writers::<impl [^\n]*>::finish_exact",
    "canonical": "decode_canonical_with_limits",
    "slot": "decode_canonical_with_limits_into_slot",
    "scope": "decode_canonical_with_scopes_into_slot",
    "scoped": r"decode_canonical_with_scopes_into_slot::\{closure#0\}",
    "field": r"decode_canonical_with_scopes_into_slot::\{closure#0\}::\{closure#0\}",
    "header": "checked_canonical_header",
    "payload": "checked_uncompressed_payload",
    "reencode": "verify_exact_frame_with_layout_code",
}


def owners(source: str, patterns: dict[str, str]) -> dict[str, str]:
    """Collect the calling functions, including both nested scope closures."""
    # Index declarations once. Unrelated functions and their very large
    # constant tables are never part of a translated block.
    headers = re.finditer(r"^fn [^\n]* \{$", source, re.M)
    wanted = re.compile(r"fn (?:" + "|".join(patterns.values()) + r")\(")
    selected = []
    for header in headers:
        if wanted.match(header[0]):
            start = header.start()
            end = source.find("\n}", start)
            if end == -1:
                raise Unsupported("unterminated MIR function")
            selected.append(source[start:end+2])
    extracted = "\n".join(selected)
    return {key: item(extracted, name + r"\([^\n]*\) -> [^\n]+") for key, name in patterns.items()}


def digest(body: str) -> str:
    """Pin normal instructions, including operands outside the projection."""
    return hashlib.sha256(instructions(body).encode()).hexdigest()


PINS = {
    "frame": "bcfab952a11e637bbb179547e070214371015942e5a9f596ff543b02c0569b7d",
    "admission": "1aecf155c7f4fcdc82e37ae09e07428dee3cfe1352cbb66eec6a7392e11e04a1",
    "binding": "f8e2fbbff85543ad39319613b2aa3227d9008d9c4f8ab3811bd7b31925603c8e",
    "position": "faf76103b20cec6331e731e56e3f74bc414c2f9a32d19471449c7916ed05e774",
    "shape": "721caa13169c9542dd7106a1bb34932b690697c2eb3c8992e2aab0a55b2f635e",
    "proof": "d9cc4c8b9035eab8fde135bac826aff1ec0a4069ee13966f9df8121ca67167e2",
    "plans": "a6dfb3aa5d2bcf207ffc25f8fca00a53d527a8d628c8e2cdfefb3171c8559665",
    "indices": "8cf7d655684f34ce1d2e74cd7ee7a7c942b950b2acb8446ed662dec5ac5e27a1",
    "ood": "a22f950a9124fa49ae19cebb46dabd6b8ab4306b61526fff5efe2f50cdd928ac",
    "authenticate": "80ee4a4627d4743ca5782537a36e9a28d95fac01288693479a3093e5eb524fc5",
    "chains": "fbfec2d5fc3b666471fdc008c6b335d6a4ad607f402327b95232b95c9d917365",
    "notify": "794358db0d2c66c485c9ccabc03070892e185a270e47be2287e832115e3a7b81",
    "body": "faa40d8471def14e8d7d254606700dcfb13fb9654726adf68fd6c3ade1ff4e64",
    "committed": "3a755fff5c577f473c61e64ee52d4274d69f5ce83140ebd42000426d23b3102b",
    "decoded": "d1334fee39b5f17f2456fc5750978da2b6db83f0a23ee33d05d9c5b5ce8104df",
    "bound": "dd9e71d45005603620858a9a66290c6f2335dc0e52078cd63f7a097044b701c7",
    "decode": "08d56e5241644b1b4abe51bc89bd6aedfde891f08edaac7287d79c45f949092d",
    "limits": "6c7d684fe89e1361c31592c1f36afa0ca79163a5b11586a3c70218dd53331041",
    "observer": "a2156b8ae501f522d5dd16ca5b30e96f51c1fb2651682e493464de0ea58c6c13",
    "header_read": "1313c7a4169201143a75357861f72f06656cf4af5f010aba0f35560bf9ec5528",
    "plain": "7e48398f0acb82d92e7eb7b021af64321f86149df00c6228ba8d683c5503c83e",
    "archive": "4f4a6d929b1c9993baeca73cc97ae3d3e635f94b09e11ac3718a65b0583f26fb",
    "checksum": "3cb3736a4462d6ada219177b5118352c188bb1394520390ea0e10a446d9662d2",
    "layout": "43d1849bb39378ae5a66d2416ec446e0f0750a18b93f5e534e328d6e0df90d1a",
    "compression": "6baff82dd2f71ff23440d35f6b92c97016c06713e195e648892c4f2665e060bb",
    "schema": "d85b2b359c86af4b7513453f08cd26f660ddcb1e58d34abb7c8f2563f263f8e7",
    "exact": "e14d28fa633112f48eb2058b81a526875a65daf32573c5cca0b5b6b9f627a071",
    "canonical": "30ec9a3544382825289329e59be89b59e26eef86eda4590b61d3a871ae23e8f8",
    "slot": "bd3de3cf79479f2984397d01fa3371b8a402fb964244fbd17036a4df983aa335",
    "scope": "8a9238a117ed2e55f5571f896ab504a538bd1a6bd296ab27d482235a3014d21a",
    "scoped": "5a17253b817c07cae87ccde281bb7a1596fb521a93ec169953d88e51a1ca5fed",
    "field": "2a1f0246ae4a39ec5182be54c52ed06730c0907469cf835aab47cee45ac62068",
    "header": "8883b1a6341c72abe0960af20cb5e4deb961aa44c2c657b2d0b64785bbab9d47",
    "payload": "c5caaa950a9beafcb82072856578e04ac83a77201feecd496b2167563dcc0d0b",
    "reencode": "4a04c488f8bd5a24aee0a29541f2282f737294ab08abc36d0c8da84305b23b74",
}


def check(prover: str, codec: str) -> None:
    """Regenerate the decision and compare every reviewed normal block."""
    bodies = owners(prover, PROVER) | owners(codec, CODEC)
    graphs = {name: blocks(body) for name, body in bodies.items()}
    wrappers(graphs)
    codec_path(graphs)
    post, start = query_flow(graphs["bound"])
    program = project(byte_flow(graphs["decode"]), post, start, *limits(prover, graphs))
    compare(program, LEAN.read_text(encoding="utf-8"))
    if bodies.keys() != PINS.keys():
        raise Unsupported("incomplete list of reviewed functions")
    for name, body in bodies.items():
        if digest(body) != PINS[name]:
            raise Unsupported(f"review changed MIR instructions in {name}")
    for name, body in bodies.items():
        print(f"{name}  {len(graphs[name])} blocks  {digest(body)}")
    fastpq_mir_blocks.check(graphs)
    fastpq_mir_extract.check(graphs)
    count = sum(map(len, graphs.values()))
    print(f"The MIR comparison matched {len(bodies)} FASTPQ and Norito functions and closures across "
          f"{count} normal blocks, the five final checks and the return after the callback.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true", help="compare the emitted projection with Lean")
    action.add_argument("--emit", type=Path, metavar="DIRECTORY", help="save both MIR files for reuse")
    parser.add_argument("--mir", type=Path, metavar="DIRECTORY", help="reuse a pair from --emit")
    args = parser.parse_args()
    if args.mir and args.emit:
        parser.error("use --mir only with --check")
    try:
        with tempfile.TemporaryDirectory() as temp:
            directory = args.mir or args.emit or Path(temp)
            prover, codec = directory / "fastpq.mir", directory / "norito.mir"
            if not args.mir:
                directory.mkdir(exist_ok=True, parents=True)
                emit(prover)
                emit(codec, codec=True)
            if args.check:
                check(prover.read_text(encoding="utf-8"), codec.read_text(encoding="utf-8"))
    except (Unsupported, OSError, subprocess.CalledProcessError) as exc:
        parser.exit(1, str(exc) + "\n")


if __name__ == "__main__":
    main()

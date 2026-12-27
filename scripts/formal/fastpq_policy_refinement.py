#!/usr/bin/env python3
"""Check the q77 verifier's segment policy against VerifierPolicy.lean.

Rustc matches complete owner token trees. Read profile constants at their
definitions and specialize the work, shape, envelope, and cost equations.
Both sealed views and the applicable limits are inputs to the Lean theorem.
The comparison covers how the statement is selected and passed to Norito,
not the encoding algorithm or the allocation behavior of the host.
"""

import argparse
from pathlib import Path
import re
from string import Template

from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/VerifierPolicy.lean"
ENGINE = "deep_engine.rs"
BINDING = "deep_binding.rs"
AIR = "air.rs"
Q77 = "air/q77.rs"
PROOF = "deep_proof.rs"
GEOMETRY = "deep_geometry.rs"
QUERY = "../../../fastpq_isi/src/compact_challenge.rs"
PUBLIC = "compact_public_columns.rs"
HASH_AIR = "../gadgets/compact_blake2b_air.rs"
SMT_AIR = "../gadgets/compact_smt_air.rs"

FUNCTIONS = {
    "max_arity": (ENGINE, "const fn max_arity(",
        None, """const fn max_arity() -> usize {
    let mut maximum = 0;
    let mut round = 0;
    while round < FRI_ARITIES.len() {
        if FRI_ARITIES[round] > maximum {
            maximum = FRI_ARITIES[round];
        }
        round += 1;
    }
    maximum
}"""),
    "arity_sum": (ENGINE, "const fn arity_sum(",
        None, """const fn arity_sum() -> usize {
    let mut sum = 0;
    let mut round = 0;
    while round < FRI_ARITIES.len() {
        sum += FRI_ARITIES[round];
        round += 1;
    }
    sum
}"""),
    "preflight": (ENGINE, "pub(super) fn preflight(",
        None, """pub(super) fn preflight(
    relation: &impl DeepRelation,
    proof_bytes: usize,
    limits: VerifierLimits,
) -> Result<()> {
    check_limits(&[
        (
            "max_proof_bytes",
            proof_bytes,
            limits.max_proof_bytes.min(deep_proof::MAX_FRAME_BYTES),
        ),
        (
            "max_compact_statement_bytes",
            relation.statement_bytes().len(),
            limits.work.max_statement_bytes,
        ),
        ("max_fri_layers", FRI_LENGTHS.len(), limits.max_fri_layers),
        ("max_queries", QUERY_COUNT, limits.max_queries),
        (
            "max_query_chunk_values",
            QUERY_CHUNK_VALUES,
            limits.max_query_chunk_values,
        ),
        (
            "max_query_path_len",
            QUERY_PATH_LEN,
            limits.max_query_path_len,
        ),
        (
            "max_fri_round_values",
            MAX_FRI_GROUP_VALUES,
            limits.max_fri_round_values,
        ),
        (
            "max_air_row_values",
            COMMITTED_COLUMN_COUNT,
            limits.max_air_row_values,
        ),
    ])?;
    Context::preflight_relation(relation).map_err(binding_error)?;
    let schema = SealedView::new(relation).schema();
    check_limits(&[
        (
            "max_trace_rows",
            schema.trace_rows,
            limits.work.max_trace_rows,
        ),
        (
            "max_trace_cells",
            schema.trace_cells(),
            limits.work.max_trace_cells,
        ),
        (
            "max_constraints",
            schema.constraints,
            limits.work.max_constraints,
        ),
        (
            "max_verifier_payload_bytes",
            verification_payload_bytes(proof_bytes, limits.max_decode_allocation_charges),
            limits.work.max_payload_bytes,
        ),
        (
            "max_verifier_work_units",
            VERIFICATION_WORK_UNITS,
            limits.work.max_work_units,
        ),
    ])
}"""),
    "payload": (ENGINE, "pub(super) const fn verification_payload_bytes(",
        None, """pub(super) const fn verification_payload_bytes(
    proof_bytes: usize,
    max_decode_allocation_charges: usize,
) -> usize {
    let admitted = if max_decode_allocation_charges < deep_proof::MAX_ALLOCATION_CHARGES {
        max_decode_allocation_charges
    } else {
        deep_proof::MAX_ALLOCATION_CHARGES
    };
    proof_bytes.saturating_add(admitted)
}"""),
    "check": (ENGINE, "fn check_limits(",
        None, """fn check_limits(limits: &[(&'static str, usize, usize)]) -> Result<()> {
    for &(name, actual, maximum) in limits {
        if actual > maximum {
            return Err(Error::VerifierLimitExceeded {
                limit: name,
                actual,
                max: maximum,
            });
        }
    }
    Ok(())
}"""),
    "committed": (ENGINE, "pub(super) fn verify_committed(",
        None, """pub(super) fn verify_committed(
    relation: &impl DeepRelation,
    bytes: &[u8],
    limits: VerifierLimits,
) -> Result<VerifiedDeepProof> {
    let result = (|| {
        preflight(relation, bytes.len(), limits)?;
        let proof = DecodedProof::decode(
            bytes,
            limits.max_proof_bytes,
            limits.max_decode_allocation_charges,
        )?;
        verify_decoded(relation, &proof, bytes.len())
    })();
    super::air::q77::observe_verification(
        relation,
        result.as_ref().map(VerifiedDeepProof::work).map_err(|_| ()),
    );
    result
}"""),
    "decoded": (ENGINE, "fn verify_decoded(",
        None, """fn verify_decoded(
    relation: &impl DeepRelation,
    proof: &DecodedProof,
    proof_bytes: usize,
) -> Result<VerifiedDeepProof> {
    let binding = Context::for_relation(relation).map_err(binding_error)?;
    verify_bound(relation, proof, proof_bytes, &binding)
}"""),
    "relation": (BINDING, "pub(super) fn preflight_relation(",
        "Context", """pub(super) fn preflight_relation(relation: &impl DeepRelation) -> Result<()> {
    let view = SealedView::new(relation);
    let schema = view.schema();
    let inner = SealedView::new(relation.deep_relation());
    let reference = inner.schema();
    if schema.trace_rows != TRACE_ROWS
        || schema.width != 342
        || schema.constraints != CONSTRAINTS
        || reference.trace_rows != schema.trace_rows
        || reference.width != schema.width
        || reference.constraints != schema.constraints
        || view.statement_bytes() != inner.statement_bytes()
    {
        return Err(BindingError::Context);
    }
    Self::check_envelope(schema.identity, view.statement_bytes())
}"""),
    "envelope": (BINDING, "fn check_envelope(",
        "Context", """fn check_envelope(identity: &str, statement: &[u8]) -> Result<()> {
    if identity.is_empty()
        || identity.len() > MAX_RELATION_IDENTITY_BYTES
        || statement.is_empty()
        || statement.len() > MAX_STATEMENT_BYTES
    {
        return Err(BindingError::Context);
    }
    Ok(())
}"""),
    "context": (BINDING, "pub(super) fn for_relation(",
        "Context", """pub(super) fn for_relation(relation: &impl DeepRelation) -> Result<Self> {
    Self::preflight_relation(relation)?;
    let view = SealedView::new(relation);
    Self::with_identity(view.schema().identity, view.statement_bytes())
}"""),
    "identity": (BINDING, "fn with_identity(",
        "Context", """fn with_identity(identity: &str, statement: &[u8]) -> Result<Self> {
    Self::check_envelope(identity, statement)?;
    let encoded = Self::encode_statement_context(identity, statement)?;
    Ok(Self {
        framing: FramingContext::new(&encoded)?,
    })
}"""),
    "encode": (BINDING, "fn encode_statement_context(",
        "Context", """fn encode_statement_context(identity: &str, statement: &[u8]) -> Result<Vec<u8>> {
    Ok(norito::encode_canonical(&StatementContext {
        relation: identity.to_owned(),
        layout: LAYOUT_ID.to_owned(),
        trace_rows: fixed_u32(TRACE_ROWS),
        lde_rows: fixed_u32(LDE_ROWS),
        columns: fixed_u32(COMMITTED_COLUMN_COUNT),
        constraints: fixed_u32(CONSTRAINTS),
        modulus: MODULUS,
        extension_nonresidue: EXTENSION_NONRESIDUE,
        lde_root: LDE_ROOT,
        coset_offset: COSET_OFFSET,
        fri_arities: FRI_ARITIES.map(fixed_u32),
        fri_lengths: FRI_LENGTHS.map(fixed_u32),
        fri_degrees: FRI_DEGREES.map(fixed_u32),
        query_count: fixed_u32(QUERY_COUNT),
        query_candidates: fixed_u32(QUERY_CANDIDATES),
        statement: statement.to_vec(),
    })?)
}"""),
    "fixed": (BINDING, "pub(super) fn fixed_u32(",
        None, """pub(super) fn fixed_u32(value: usize) -> u32 {
    u32::try_from(value).expect("fixed DEEP geometry constant fits u32")
}"""),
    "cells": (AIR, "#[must_use] pub const fn trace_cells(",
        "AirSchema", """#[must_use]
pub const fn trace_cells(&self) -> usize {
    self.trace_rows.saturating_mul(self.width)
}"""),
    "view": (Q77, "pub(in crate::backend) const fn new(relation:",
        "impl <'a, R: DeepRelation> SealedView<'a, R>", """pub(in crate::backend) const fn new(relation: &'a R) -> Self {
    Self(relation)
}"""),
    "statement": (Q77, "fn statement_bytes(",
        "impl <R: DeepRelation> SemanticAir for SealedView<'_, R>", """fn statement_bytes(&self) -> &[u8] {
    self.0.statement_bytes()
}"""),
    "exact": (Q77, "#[must_use] pub const fn exact(statement_bytes:",
        "VerifierLimits", """#[must_use]
pub const fn exact(statement_bytes: usize) -> Self {
    Self {
        work: WorkLimits {
            max_trace_rows: TRACE_ROWS,
            max_trace_cells: TRACE_ROWS * COLUMN_COUNT,
            max_constraints: CONSTRAINTS,
            max_statement_bytes: statement_bytes,
            max_payload_bytes: deep_engine::verification_payload_bytes(
                deep_proof::MAX_FRAME_BYTES,
                deep_proof::MAX_ALLOCATION_CHARGES,
            ),
            max_work_units: deep_engine::VERIFICATION_WORK_UNITS,
        },
        max_proof_bytes: deep_proof::MAX_FRAME_BYTES,
        max_fri_layers: FRI_LENGTHS.len(),
        max_queries: QUERY_COUNT,
        max_query_chunk_values: deep_engine::QUERY_CHUNK_VALUES,
        max_query_path_len: deep_engine::QUERY_PATH_LEN,
        max_fri_round_values: deep_engine::MAX_FRI_GROUP_VALUES,
        max_air_row_values: COMMITTED_COLUMN_COUNT,
        max_decode_allocation_charges: deep_proof::MAX_ALLOCATION_CHARGES,
    }
}"""),
    "segment": (Q77, "#[must_use] pub const fn for_segment(segment:",
        "VerifierLimits", """#[must_use]
pub const fn for_segment(segment: VerifyLimits, max_decode_allocation_charges: usize) -> Self {
    Self {
        work: Self::exact(segment.max_batch_bytes).work,
        max_proof_bytes: segment.max_proof_bytes,
        max_fri_layers: segment.max_fri_layers,
        max_queries: segment.max_queries,
        max_query_chunk_values: segment.max_query_chunk_values,
        max_query_path_len: segment.max_query_path_len,
        max_fri_round_values: segment.max_fri_round_values,
        max_air_row_values: segment.max_air_row_values,
        max_decode_allocation_charges,
    }
}"""),
}

SCHEMA = """fn schema(&self) -> AirSchema {
    let declared = self.0.schema();
    AirSchema {
        identity: declared.identity,
        trace_rows: declared.trace_rows,
        width: declared.width,
        constraints: declared.constraints,
        numerator_degree_bound: UNMASKED_NUMERATOR_DEGREE_BOUND,
    }
}"""

CONTEXT = """#[derive(NoritoSerialize, norito::NoritoSchema)]
#[norito_schema(
    name = "fastpq_prover::backend::deep_binding::StatementContext",
    frame = "fastpq_prover::deep::StatementContextV1"
)]
struct StatementContext {
    relation: String,
    layout: String,
    trace_rows: u32,
    lde_rows: u32,
    columns: u32,
    constraints: u32,
    modulus: u64,
    extension_nonresidue: u64,
    lde_root: u64,
    coset_offset: u64,
    fri_arities: [u32; 5],
    fri_lengths: [u32; 6],
    fri_degrees: [u32; 6],
    query_count: u32,
    query_candidates: u32,
    statement: Vec<u8>,
}"""

INTERFACE = """structure Schema where
  rows : Nat
  width : Nat
  constraints : Nat
  deriving DecidableEq

structure Relation where
  outer : Schema
  inner : Schema
  identity : List UInt8
  statement : List UInt8
  reference : List UInt8

structure Limits where
  proof : Nat
  statement : Nat
  layers : Nat
  queries : Nat
  chunks : Nat
  path : Nat
  arity : Nat
  row : Nat
  traceRows : Nat
  cells : Nat
  constraints : Nat
  payload : Nat
  work : Nat
  allocation : Nat"""

RULES = Template("""def work := $constraints + 2*$width + 2*$retained + $chunks + $count*($retained + $leaf + $arities.sum) + $terminal

def envelope (r : Relation) : Bool :=
  decide (r.outer = ⟨$rows,$width,$constraints⟩ ∧ r.inner = r.outer ∧ r.statement = r.reference ∧
    0 < r.identity.length ∧ r.identity.length ≤ $identity ∧
    0 < r.statement.length ∧ r.statement.length ≤ $statement*1024)

def check : List (Nat × Nat) → Bool
  | [] => true
  | (actual,limit)::xs => if actual > limit then false else check xs

def geometry (r : Relation) (l : Limits) (n : Nat) :=
  [(n,min l.proof $frame),(r.statement.length,l.statement),($layers,l.layers),($count,l.queries),
    ($chunks,l.chunks),($path,l.path),($arity,l.arity),($retained,l.row)]

def costs (bits : Nat) (r : Relation) (l : Limits) (n : Nat) :=
  [(r.outer.rows,l.traceRows),(min (2^bits-1) (r.outer.rows * r.outer.width),l.cells),
    (r.outer.constraints,l.constraints),(min (2^bits-1) (n + min l.allocation $allocation),l.payload),
    (work,l.work)]

def preflight (bits : Nat) (r : Relation) (l : Limits) (n : Nat) :=
  check (geometry r l n) && envelope r && check (costs bits r l n)""")


def sources() -> dict[str, str]:
    """Read the original engine, relation, statement, and geometry owners."""
    paths = (ENGINE, BINDING, AIR, Q77, PROOF, GEOMETRY, QUERY, PUBLIC, HASH_AIR, SMT_AIR)
    return {path: (SRC / path).read_text(encoding="utf-8") for path in paths}


def translate(files: dict[str, str]) -> str:
    """Reduce only the admitted literal shapes and fixed Rust expressions."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern

    def fixed(path: str, key: str, pattern: str, owner: str | None = None) -> None:
        hit = _declaration(code[path], _source_code(pattern), owner, path)
        actual[key] = files[path][hit.start():hit.end()]
        expected[key] = pattern

    def rhs(path: str, tag: str) -> str:
        hit = _declaration(code[path], tag, None, path)
        return code[path][hit.end():code[path].index(";", hit.end())].strip()

    def number(path: str, name: str, scale: int = 0) -> int:
        visibility = "pub" if path in (QUERY, HASH_AIR) else "pub(super)"
        tag = f"{visibility} const {name}: usize ="
        expr = rhs(path, tag)
        parts = [part.strip() for part in expr.split("*")]
        if not re.fullmatch(r"[1-9][0-9_]{0,12}", parts[0]) or parts[1:] != ["1024"] * scale:
            raise ValueError(f"unsupported {name} expression")
        fixed(path, name, f"{tag} {expr};")
        return int(parts[0].replace("_", ""))

    def vector(name: str, n: int) -> list[int]:
        tag = f"pub(super) const {name}: [usize; {n}] ="
        expr = rhs(GEOMETRY, tag)
        fields = [term.strip() for term in expr[1:-1].split(",")]
        if (not expr.startswith("[") or not expr.endswith("]") or len(fields) != n or
                not all(re.fullmatch(r"[1-9][0-9_]{0,12}", x) for x in fields)):
            raise ValueError(f"expected {n} literal {name} entries")
        fixed(GEOMETRY, name, f"{tag} {expr};")
        return [int(x.replace("_", "")) for x in fields]

    fixed(AIR, "AirSchema", """#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AirSchema {
    pub identity: &'static str,
    pub trace_rows: usize,
    pub width: usize,
    pub constraints: usize,
    pub numerator_degree_bound: usize,
}""")
    fixed(AIR, "WorkLimits", """#[allow(
    clippy::struct_field_names,
    reason = "every field is an inclusive ceiling, named like the crate's other limit types"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkLimits {
    pub max_trace_rows: usize,
    pub max_trace_cells: usize,
    pub max_constraints: usize,
    pub max_statement_bytes: usize,
    pub max_payload_bytes: usize,
    pub max_work_units: usize,
}""")
    fixed(Q77, "VerifierLimits", """#[allow(
    clippy::struct_field_names,
    reason = "every field but `work` is an inclusive ceiling, named like the crate's other limit types"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifierLimits {
    pub work: WorkLimits,
    pub max_proof_bytes: usize,
    pub max_fri_layers: usize,
    pub max_queries: usize,
    pub max_query_chunk_values: usize,
    pub max_query_path_len: usize,
    pub max_fri_round_values: usize,
    pub max_air_row_values: usize,
    pub max_decode_allocation_charges: usize,
}""")
    # Rustc expands field doc comments as attributes when matching tokens.
    for key in ("AirSchema", "WorkLimits", "VerifierLimits"):
        actual[key] = re.sub(r"(?m)^[ \t]*///[^\n]*$", "", actual[key])
    fixed(Q77, "schema", SCHEMA, "impl <R: DeepRelation> SemanticAir for SealedView<'_, R>")
    fixed(BINDING, "context_type", CONTEXT)
    fixed(BINDING, "nonresidue", "pub(super) const EXTENSION_NONRESIDUE: u64 = 7;")
    fixed(GEOMETRY, "candidates", "pub(super) const QUERY_CANDIDATES: usize = "
          "fastpq_isi::compact_challenge::QUERY_CANDIDATES;")
    fixed(QUERY, "tape", "pub const QUERY_CANDIDATES: usize = 87;")
    fixed(GEOMETRY, "degrees", "pub(super) const FRI_DEGREES: [usize; 6] = "
          "[131_072, 8_192, 512, 64, 8, 2];")
    fixed(GEOMETRY, "root", "pub(super) const LDE_ROOT: u64 = 0x35c4_528b_4aa6_2eb8;")
    fixed(GEOMETRY, "coset", "pub(super) const COSET_OFFSET: u64 = FASTPQ_FINAL_V1.omega_coset;")
    identity = number(BINDING, "MAX_RELATION_IDENTITY_BYTES")
    statement = number(BINDING, "MAX_STATEMENT_BYTES", 1)
    frame = number(PROOF, "MAX_FRAME_BYTES")
    allocation = number(PROOF, "MAX_ALLOCATION_CHARGES", 2) * 1024**2
    fixed(PROOF, "terminal", "pub(super) const TERMINAL_VALUES: usize = FRI_LENGTHS[5];")
    rows = number(GEOMETRY, "TRACE_ROWS")
    lde = number(GEOMETRY, "LDE_ROWS")
    constraints = number(GEOMETRY, "CONSTRAINTS")
    fixed(GEOMETRY, "queries", "pub(super) const QUERY_COUNT: usize = "
          "fastpq_isi::compact_challenge::QUERY_COUNT;")
    count = number(QUERY, "QUERY_COUNT")
    arities = vector("FRI_ARITIES", 5)
    lengths = vector("FRI_LENGTHS", 6)
    if lde != lengths[0] or lde & (lde-1) or any(
            lengths[i+1]*a != lengths[i] for i, a in enumerate(arities)):
        raise ValueError("inconsistent LDE or FRI domain sizes")
    fixed(SMT_AIR, "smt", "pub const COLUMN_COUNT: usize = compact_blake2b_air::COLUMN_COUNT + 4 * 8;")
    width = number(HASH_AIR, "COLUMN_COUNT") + 4 * 8
    if width != 342:
        raise ValueError("sealed relation width differs from the complete AIR row")
    retained = width - number(PUBLIC, "PUBLIC_COLUMN_COUNT")
    if retained <= 0:
        raise ValueError("empty retained row")
    fixed(PUBLIC, "retained", "pub(super) const COMMITTED_COLUMN_COUNT: usize = "
          "COLUMN_COUNT - PUBLIC_COLUMN_COUNT;")
    chunks = number(ENGINE, "QUERY_CHUNK_VALUES")
    fixed(ENGINE, "leaf", "const QUOTIENT_LEAF_VALUES: usize = QUERY_CHUNK_VALUES + 1;")
    fixed(ENGINE, "largest", "pub(super) const MAX_FRI_GROUP_VALUES: usize = max_arity();")
    fixed(ENGINE, "path", "pub(super) const QUERY_PATH_LEN: usize = LDE_ROWS.ilog2() as usize;")
    fixed(ENGINE, "work", """pub(super) const VERIFICATION_WORK_UNITS: usize = CONSTRAINTS
        + 2 * COLUMN_COUNT + 2 * COMMITTED_COLUMN_COUNT + QUERY_CHUNK_VALUES
        + QUERY_COUNT * (COMMITTED_COLUMN_COUNT + QUOTIENT_LEAF_VALUES + arity_sum())
        + deep_proof::TERMINAL_VALUES;""")
    match_rust_tokens(actual, expected, ROOT)
    return RULES.substitute(constraints=constraints, width=width, retained=retained,
                            chunks=chunks, count=count, leaf=chunks+1, terminal=lengths[-1],
                            arities="[" + ",".join(map(str, arities)) + "]", rows=rows,
                            identity=identity, statement=statement, frame=frame,
                            layers=len(lengths), path=lde.bit_length()-1, arity=max(arities),
                            allocation=allocation)


def check(files: dict[str, str], lean: str) -> None:
    """Compare the typed inputs and all preflight calculations."""
    for rule in (INTERFACE + "\n\n" + translate(files)).split("\n\n"):
        header = " ".join(rule.split()[:2])
        if lean.count("\n" + header + " ") != 1 or "\n" + rule + "\n\n" not in lean:
            raise ValueError(f"policy projection differs at {header}")


def main() -> None:
    """Check this checkout or print the specialized Lean definitions."""
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(translate(sources()))
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"))
            print("Matched the q77 verifier geometry, statement envelope, costs and preflight.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()

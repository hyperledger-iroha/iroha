#!/usr/bin/env python3
"""Translate the FASTPQ mask draw loop and its production replay plan.

Check the call path from ProducerPlan::build through the validated matrix.
Regenerate widths, retry bounds, canonical comparisons and three ordered
slice fills. Literal rustc patterns constrain the surrounding methods.
Standard slice iteration, name resolution and the RNG's returned
word sequence are inputs. Execution starts after successful allocation.
"""

import argparse
import re
from string import Template

from fastpq_payload_refinement import (
    FIELD, FP4, FUNCTIONS as PAYLOAD, GEOMETRY, HASH_AIR, PUBLIC, ROOT, SMT_AIR, SRC,
)
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

LEAN = ROOT / "formal/lean/Fastpq/Security/EntropyProgram.lean"
REPLAY = "deep_masked_replay.rs"
BACKEND = "../backend.rs"
CHALLENGE = "../../../fastpq_isi/src/compact_challenge.rs"
PARAMS = "../../../fastpq_isi/src/params.rs"

PROVER = "deep_prover.rs"
SOURCE = "deep_trace_source.rs"
PRODUCER = "impl <'a, R: DeepRelation> ProducerPlan<'a, R>"

FUNCTIONS = {
    **{k: PAYLOAD[k] for k in ("allocate", "buffer", "buffer_mut")},
    "admission": (PROVER, "pub(super) fn build(", PRODUCER,
        """pub(super) fn build(
    self,
    source: impl FnOnce() -> Result<OwnedTraceSource>,
    rng: &mut impl TryCryptoRng,
) -> Result<Vec<u8>> {
    self.build_with_replay(rng, |limits, rng| source()?.into_replay(limits, rng))
}"""),
    "observation": (PROVER, "fn build_with_replay<", PRODUCER,
        """fn build_with_replay<T: TryCryptoRng>(
    self,
    rng: &mut T,
    initialize: impl FnOnce(ReplayLimits, &mut T) -> Result<MaskedTraceReplay>,
) -> Result<Vec<u8>> {
    let relation = self.relation;
    super::air::q77::observe_proof_admitted(relation, self.payload_bytes, self.work_units);
    let result = self.build_unobserved(rng, initialize);
    super::air::q77::observe_proof(relation, &result);
    result
}"""),
    "producer": (PROVER, "fn build_unobserved<", PRODUCER,
        """fn build_unobserved<T: TryCryptoRng>(
    self,
    rng: &mut T,
    initialize: impl FnOnce(ReplayLimits, &mut T) -> Result<MaskedTraceReplay>,
) -> Result<Vec<u8>> {
    let Self {
        relation,
        binding,
        replay: replay_plan,
        replay_limits,
        quotient: quotient_plan,
        coefficient,
        fri,
        terminal,
        limits,
        ..
    } = self;
    super::deep_leaf_batch::preflight_execution(limits.digest_execution)?;
    let stream = stream_limits(limits);
    let geometry = DeepGeometry::new()?;
    let mut transcript = Transcript::new(binding.clone());
    if transcript.challenge().map_err(binding_error)? != Message::Dummy {
        return Err(invalid(
            "DEEP producer did not begin with dummy transcript message",
        ));
    }
    let mut replay = initialize(replay_limits, rng)?;
    if replay.plan() != replay_plan {
        return Err(invalid("DEEP producer replay plan drift"));
    }
    let (row_root, row_cache) =
        commit_row_oracle(replay_plan, &binding, &mut replay, stream, &mut transcript)?;
    let alphas = fields(&mut transcript, CONSTRAINTS)?;
    let quotient = quotient_plan.build(&mut replay, &alphas)?;
    let chunks = quotient.chunks();
    let (quotient_root, quotient_cache) = commit_quotient_oracle(
        coefficient,
        &binding,
        &[chunks[0], chunks[1], replay.composition_mask()],
        stream,
        &mut transcript,
    )?;
    let (ood, composition) = commit_ood_composition(
        relation,
        &geometry,
        &replay,
        chunks,
        &alphas,
        &mut transcript,
    )?;
    let fri_layers = commit_fri_layers(
        &binding,
        &fri,
        terminal,
        &composition,
        &mut transcript,
        stream,
        limits.work.max_payload_bytes,
    )?;
    let queries = query_challenge(&mut transcript)?;
    let plans = OpeningPlans::new(&queries)?;
    let row = open_cached_rows(row_cache, &mut replay, &queries, limits.digest_execution)?;
    same_root(row_root, row.root)?;
    let (quotients, quotient_siblings) = open_quotient_masks(
        quotient_cache,
        coefficient,
        &queries,
        &[chunks[0], chunks[1], replay.composition_mask()],
        quotient_root,
        limits.digest_execution,
    )?;
    let rounds = open_fri_rounds(
        &fri,
        fri_layers.caches,
        &composition,
        &fri_layers.folded,
        &fri_layers.roots,
        &plans,
        limits.digest_execution,
    )?;
    let proof = DeepProof {
        row_root: row_root.into(),
        quotient_root: quotient_root.into(),
        fri_roots: fri_layers.roots.into_iter().map(Into::into).collect(),
        ood,
        rows: row.rows,
        quotients,
        row_siblings: row.siblings.into_iter().map(Into::into).collect(),
        quotient_siblings: quotient_siblings.into_iter().map(Into::into).collect(),
        rounds,
        terminal: fri_layers.terminal.terminal()?.to_vec(),
    };
    deep_proof::preflight(&proof, &queries)?;
    let bytes = encode_bounded(&proof, limits.max_proof_bytes)?;
    drop(fri_layers.folded);
    drop(composition);
    drop(quotient);
    drop(replay);
    self_check(relation, &bytes, limits.max_proof_bytes)?;
    Ok(bytes)
}"""),
    "projection": (SOURCE, "pub(super) fn into_replay(", "OwnedTraceSource",
        """pub(super) fn into_replay(
    self,
    limits: ReplayLimits,
    rng: &mut impl TryCryptoRng,
) -> Result<MaskedTraceReplay> {
    MaskedTraceReplay::from_validated_matrix(MaskedReplayPlan::new(limits)?, self.0, rng)
}"""),
    "replay": (REPLAY, "pub(super) fn from_validated_matrix(", "MaskedTraceReplay",
        """pub(super) fn from_validated_matrix(
    plan: MaskedReplayPlan,
    mut coefficients: TraceMatrix,
    rng: &mut impl TryCryptoRng,
) -> Result<Self> {
    if coefficients.len() != plan.coefficient_bytes / size_of::<u64>() {
        return Err(invalid(
            "physical source requires the fixed complete projected matrix",
        ));
    }
    let entropy = ReplayEntropy::sample(plan, rng)?;
    coefficients
        .par_chunks_exact_mut(plan.rows)
        .for_each(|column| cyclotomic::ifft(column, plan.trace_domain));
    Ok(Self {
        plan,
        coefficients,
        entropy,
        remaining_passes: plan.max_passes,
    })
}"""),
    "plan": (REPLAY, "pub(super) fn new(limits: ReplayLimits)", "MaskedReplayPlan", """pub(super) fn new(limits: ReplayLimits) -> Result<Self> {
    Self::with_shape(
        TRACE_ROWS,
        COMMITTED_COLUMN_COUNT,
        342,
        TRACE_MASK_COEFFICIENTS,
        QUOTIENT_MASK_COEFFICIENTS,
        limits,
    )
}"""),
    "shape": (REPLAY, "fn with_shape(", "MaskedReplayPlan", """fn with_shape(
    rows: usize,
    width: usize,
    source_width: usize,
    trace_mask: usize,
    quotient_mask: usize,
    limits: ReplayLimits,
) -> Result<Self> {
    if !rows.is_power_of_two()
        || rows > TRACE_ROWS
        || width == 0
        || width > COMMITTED_COLUMN_COUNT
        || source_width < width
        || source_width > 342
        || trace_mask == 0
        || trace_mask > rows
        || quotient_mask == 0
        || quotient_mask > rows
        || limits.max_full_passes == 0
    {
        return Err(invalid(
            "masked replay requires bounded exact source and mask extents",
        ));
    }
    let stripes = LDE_ROWS / TRACE_ROWS;
    let lde_rows = mul(rows, stripes)?;
    let domain =
        FriDomain::from_lde_parameters(LDE_ROOT, LDE_ROWS.ilog2(), lde_rows, COSET_OFFSET)?;
    let trace_domain = Domain {
        log_size: rows.ilog2(),
        generator: field_pow(domain.generator, stripes as u64),
    };
    let cells = mul(rows, width)?;
    let coefficient_bytes = mul(cells, size_of::<u64>())?;
    let entropy_coordinates = add(
        mul(width, trace_mask)?,
        mul(add(quotient_mask, mul(2, rows)?)?, 4)?,
    )?;
    let entropy_bytes = mul(entropy_coordinates, size_of::<u64>())?;
    let max_selected = 2 * QUERY_COUNT;
    let selected_bytes = mul(mul(max_selected, width)?, size_of::<u64>())?;
    let payload_bytes = add(
        mul(2, coefficient_bytes)?,
        add(entropy_bytes, selected_bytes)?,
    )?;
    let coordinate_log =
        usize::BITS as usize - (entropy_coordinates - 1).leading_zeros() as usize;
    let entropy_attempts = add(
        fastpq_isi::FASTPQ_REQUIRED_SECURITY_BITS_V1 as usize,
        coordinate_log,
    )?
    .div_ceil($divisor);
    let maximum_column_transforms = mul(width, add(1, mul(stripes, limits.max_full_passes)?)?)?;
    let transforms = mul(maximum_column_transforms, transform_work(rows)?)?;
    let entropy_work = mul(entropy_coordinates, add(entropy_attempts, 3)?)?;
    let replay_work = mul(
        limits.max_full_passes,
        add(
            mul(mul(cells, stripes)?, 8)?,
            mul(mul(max_selected, stripes)?, add(width, 2)?)?,
        )?,
    )?;
    let work_units = add(
        add(transforms, entropy_work)?,
        add(
            replay_work,
            add(mul(mul(rows, source_width)?, 4)?, mul(cells, 3)?)?,
        )?,
    )?;
    limit(
        "max_deep_replay_payload_bytes",
        payload_bytes,
        limits.max_payload_bytes,
    )?;
    limit(
        "max_deep_replay_work_units",
        work_units,
        limits.max_work_units,
    )?;
    limit(
        "max_deep_replay_addressable_bytes",
        payload_bytes,
        isize::MAX as usize,
    )?;
    Ok(Self {
        rows,
        width,
        source_width,
        trace_mask,
        quotient_mask,
        stripes,
        max_selected,
        domain,
        trace_domain,
        max_passes: limits.max_full_passes,
        payload_bytes,
        work_units,
        coefficient_bytes,
        stripe_bytes: coefficient_bytes,
        entropy_bytes,
        selected_bytes,
        maximum_column_transforms,
        entropy_attempts,
    })
}"""),
    "add": (REPLAY, "fn add(a:", None, """fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or_else(|| invalid("DEEP replay resource addition overflow"))
}"""),
    "mul": (REPLAY, "fn mul(a:", None, """fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| invalid("DEEP replay resource multiplication overflow"))
}"""),
    "draw": (REPLAY, "fn sample(plan:", "ReplayEntropy", """fn sample(plan: MaskedReplayPlan, rng: &mut impl TryCryptoRng) -> Result<Self> {
    let mut trace = SecretPolynomial::zeroed(plan.width * plan.trace_mask)?;
    let mut quotient = SecretPolynomial::zeroed(plan.quotient_mask)?;
    let mut composition = SecretPolynomial::zeroed(2 * plan.rows)?;
    for value in trace.iter_mut() {
        *value = sample_base(rng, plan.entropy_attempts)?;
    }
    for value in quotient.iter_mut().chain(composition.iter_mut()) {
        let mut coordinates = zeroize::Zeroizing::new([0; 4]);
        for coordinate in coordinates.iter_mut() {
            *coordinate = sample_base(rng, plan.entropy_attempts)?;
        }
        *value = F::new(*coordinates).expect("rejection-sampled canonical coordinates");
    }
    Ok(Self {
        trace,
        quotient,
        composition,
    })
}"""),
    "base": (REPLAY, "fn sample_base(", None, """fn sample_base(rng: &mut impl TryCryptoRng, attempts: usize) -> Result<u64> {
    for _ in 0..attempts {
        let value = rng
            .try_next_u64()
            .map_err(|_| invalid("DEEP private entropy source failed"))?;
        if value < GOLDILOCKS_MODULUS {
            return Ok(value);
        }
    }
    Err(invalid("DEEP private entropy rejection budget exhausted"))
}"""),
    "constructor": (FIELD, "#[must_use] pub fn new(coefficients:", FP4, """#[must_use]
pub fn new(coefficients: [u64; 4]) -> Option<Self> {
    coefficients
        .iter()
        .all(|coefficient| *coefficient < GOLDILOCKS_MODULUS_V1)
        .then_some(Self { coefficients })
}"""),
}

PROGRAM = Template("""def traceSize := $width * (2 * $queries + 8)
def quotientSize := $queries + 1
def compositionSize := 2 * $rows
def coordinates := traceSize + (quotientSize + compositionSize) * 4
def coordinateLog := (coordinates - 1).log2 + 1
def attempts := ($bits + coordinateLog + $decrement) / $divisor

def base : Nat → Reader Nat
  | 0, _ => none
  | _+1, [] => none
  | a+1, x::xs => if x < $modulus then some (x,xs) else base a xs

def fill {X : Type} (read : Reader X) : Nat → Reader (List X)
  | 0, raw => some ([],raw)
  | n+1, raw => do
    let (x,rest) ← read raw
    let (xs,rest) ← fill read n rest
    return (x::xs,rest)

def quartic : Reader Tape := fun raw => do
  let (xs,rest) ← fill (base attempts) 4 raw
  if xs.all (fun x => x < $modulus) then some (xs,rest) else none

def buffers (tr q c : Nat) : Reader Buffers := fun raw => do
  let (t,rest) ← fill (base attempts) tr raw
  let (qc,rest) ← fill quartic (q+c) rest
  return (⟨t,qc.take q,qc.drop q⟩,rest)

def sample := buffers traceSize quotientSize compositionSize
""")


def sources() -> dict[str, str]:
    """Load the owners of the sampling loop, typed buffers and production sizes."""
    paths = {item[0] for item in FUNCTIONS.values()} | {
        GEOMETRY, HASH_AIR, PUBLIC, SMT_AIR, BACKEND, CHALLENGE, PARAMS,
    }
    return {path: (SRC / path).read_text(encoding="utf-8") for path in paths}


def translate(files: dict[str, str]) -> str:
    """Lower the closed Rust patterns to a cursor and ordered array fills."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern

    def fixed(path: str, key: str, pattern: str) -> None:
        hit = _declaration(code[path], pattern, None, path)
        actual[key] = files[path][hit.start():hit.end()]
        expected[key] = pattern

    def numeric(path: str, tag: str, key: str) -> int:
        hit = _declaration(code[path], tag, None, path)
        end = code[path].index(";", hit.end())
        literal = code[path][hit.end():end].strip()
        if not re.fullmatch(r"(?:[1-9][0-9_]{0,8}|0x[0-9a-f_]{1,20})", literal):
            raise ValueError(f"expected an unsigned literal for {tag}")
        fixed(path, key, f"{tag} {literal};")
        return int(literal, 0)

    rows = numeric(GEOMETRY, "pub(super) const TRACE_ROWS: usize =", "rows")
    queries = numeric(CHALLENGE, "pub const QUERY_COUNT: usize =", "queries")
    bits = numeric(PARAMS, "pub const FASTPQ_REQUIRED_SECURITY_BITS_V1: u32 =", "bits")
    air = numeric(HASH_AIR, "pub const COLUMN_COUNT: usize =", "air")
    public = numeric(PUBLIC, "pub(super) const PUBLIC_COLUMN_COUNT: usize =", "public")
    fixed(SMT_AIR, "smt", "pub const COLUMN_COUNT: usize = compact_blake2b_air::COLUMN_COUNT + 4 * 8;")
    fixed(PUBLIC, "retained", "pub(super) const COMMITTED_COLUMN_COUNT: usize = "
          "COLUMN_COUNT - PUBLIC_COLUMN_COUNT;")
    width = air + 4 * 8 - public
    if width <= 0:
        raise ValueError("expected a positive retained column count")
    for name, value in (("TRACE", "2 * QUERY_COUNT + 8"), ("QUOTIENT", "QUERY_COUNT + 1")):
        key = name + "_MASK_COEFFICIENTS"
        fixed(CHALLENGE, name, f"pub const {key}: usize = {value};")
        fixed(REPLAY, key, f"pub(super) const {key}: usize = fastpq_isi::compact_challenge::{key};")
    modulus = numeric(BACKEND, "const GOLDILOCKS_MODULUS: u64 =", "modulus")
    if modulus != numeric(FIELD, "pub const GOLDILOCKS_MODULUS_V1: u64 =", "limb"):
        raise ValueError("sampling and Fp4 construction use different moduli")
    hit = re.search(r"\.\s*div_ceil\(\s*([1-9][0-9]{0,3})\s*\)", _source_code(actual["shape"]))
    if hit is None:
        raise ValueError("expected an explicit positive rejection-budget divisor")
    divisor = int(hit[1])
    expected["shape"] = Template(expected["shape"]).substitute(divisor=divisor)
    match_rust_tokens(actual, expected, ROOT)
    return PROGRAM.substitute(width=width, queries=queries, rows=rows, bits=bits,
                              decrement=divisor-1, divisor=divisor, modulus=modulus)


def check(files: dict[str, str], lean: str) -> None:
    """Check the Lean region used by the pointwise and probability theorems."""
    region = "-- Begin Rust sampling program\n" + translate(files) + "-- End Rust sampling program\n"
    if lean.count(region) != 1:
        raise ValueError("Rust mask sampler differs from EntropyProgram.lean")


def main() -> None:
    """Check the source translation or display the generated Lean program."""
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
            print("Matched the FASTPQ rejection budget, RNG cursor and all three mask slices.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()

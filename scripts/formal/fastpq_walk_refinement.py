#!/usr/bin/env python3
"""Check the q77 FRI walk source projection and specialize the five layers.

The projection starts at decoded and preflighted group data. It uses the
implementation's arities, domain lengths and terminal size. The folded
values, prepared composition and hash decisions are owned by callbacks.
The terminal projection checks the initial generator, every domain fold
and the nested coefficient scan using the model's field operations.
The translator compares complete owner token trees with rustc.
"""

import argparse
from pathlib import Path
import re
from string import Template

from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/WalkRefinement.lean"
BACKEND = "../backend.rs"
TERMINAL = LEAN.with_name("TerminalSource.lean")
BEGIN_TERMINAL = "-- Begin translated terminal.\n"
END_TERMINAL = "-- End translated terminal."
ENGINE = "deep_engine.rs"
PROOF = "deep_proof.rs"
FIBER = "deep_proof/fri_values.rs"
GEOMETRY = "deep_geometry.rs"
BEGIN = "-- Begin translated walk.\n"
END = "-- End translated walk."
FUNCTIONS = {
    "initial": (GEOMETRY, "pub(super) fn new()", "DeepGeometry", """pub(super) fn new() -> Result<Self> {
        let params = Self::polynomial_parameters();
        let trace_generator = FixedTraceDomain::new(&params, TRACE_ROWS)?.generator;
        if params.lde_log_size != 23
            || trace_generator != FASTPQ_FINAL_V1.trace_root
            || field_pow(LDE_ROOT, 16) != FASTPQ_FINAL_V1.lde_root
            || FRI_LENGTHS[0] != LDE_ROWS
            || FRI_DEGREES[0] != 2 * TRACE_ROWS
        {
            return Err(shape(
                "DEEP geometry does not extend the exact execution subgroup",
            ));
        }
        for round in 0..FRI_ARITIES.len() {
            if FRI_LENGTHS[round] / FRI_ARITIES[round] != FRI_LENGTHS[round + 1]
                || FRI_DEGREES[round] / FRI_ARITIES[round] != FRI_DEGREES[round + 1]
                || !FRI_LENGTHS[round].is_multiple_of(FRI_ARITIES[round])
                || !FRI_DEGREES[round].is_multiple_of(FRI_ARITIES[round])
            {
                return Err(shape("DEEP folding domains and degrees are inconsistent"));
            }
        }
        let domain = FriDomain::from_lde_parameters(LDE_ROOT, 23, LDE_ROWS, COSET_OFFSET)?;
        Ok(Self {
            domain,
            trace_generator,
            public_columns: PublicColumnReconstruction::new(&params)?,
        })
    }"""),
    "domain": (GEOMETRY, "pub(super) const fn domain(", "DeepGeometry", """pub(super) const fn domain(&self) -> FriDomain {
        self.domain
    }"""),
    "lde": (BACKEND, "pub fn from_lde_parameters(", "FriDomain", """pub fn from_lde_parameters(
        lde_root: u64,
        lde_log_size: u32,
        domain_size: usize,
        offset: u64,
    ) -> Result<Self> {
        if domain_size == 0 || !domain_size.is_power_of_two() {
            return Err(Error::FriDomainSize {
                length: domain_size,
                arity: 1,
            });
        }
        let domain_log = domain_size.ilog2();
        if domain_log > lde_log_size {
            return Err(Error::FriDomainSize {
                length: domain_size,
                arity: 1usize << lde_log_size,
            });
        }
        let root_stride = 1u64 << (lde_log_size - domain_log);
        Ok(Self {
            generator: field_pow(lde_root, root_stride),
            offset,
        })
    }"""),
    "folded": (BACKEND, "pub fn folded(", "FriDomain", """pub fn folded(self, arity: usize) -> Self {
        let exponent = u64::try_from(arity).expect("FRI arity fits u64");
        Self {
            generator: field_pow(self.generator, exponent),
            offset: field_pow(self.offset, exponent),
        }
    }"""),
    "coefficients": (BACKEND, "pub(crate) fn evaluations_have_degree_below(", "FriDomain", """pub(crate) fn evaluations_have_degree_below(
        self,
        values: &[GoldilocksFp4V1],
        degree_bound: usize,
    ) -> Result<bool> {
        if values.is_empty() || !values.len().is_power_of_two() {
            return Err(Error::FriDomainSize {
                length: values.len(),
                arity: 1,
            });
        }
        if degree_bound == 0 || degree_bound > values.len() {
            return Err(Error::FriTerminalDegreeBound {
                degree_bound,
                domain_len: values.len(),
            });
        }
        let inverse_len =
            field_inverse(
                u64::try_from(values.len()).map_err(|_| Error::FriDomainSize {
                    length: values.len(),
                    arity: values.len(),
                })?,
            );
        let inverse_generator = field_inverse(self.generator);
        let mut inverse_frequency = field_pow(
            inverse_generator,
            u64::try_from(degree_bound).expect("terminal FRI degree bound fits u64"),
        );
        for _degree in degree_bound..values.len() {
            let mut coefficient = GoldilocksFp4V1::ZERO;
            let mut twiddle = FIELD_ONE;
            for &value in values {
                coefficient = coefficient.add(value.mul_base(twiddle));
                twiddle = mul_mod(twiddle, inverse_frequency);
            }
            if !coefficient.mul_base(inverse_len).is_zero() {
                return Ok(false);
            }
            inverse_frequency = mul_mod(inverse_frequency, inverse_generator);
        }
        Ok(true)
    }"""),
    "walk": (ENGINE, "#[allow(clippy::too_many_arguments, reason = )] fn walk_chains(", None, """#[allow(
    clippy::too_many_arguments,
    reason = "fixed reconstruction dependencies and internal authentication callback"
)]
fn walk_chains(
    geometry: &DeepGeometry,
    composition: &DeepComposition,
    lambda: F,
    betas: &[F; 5],
    queries: &[usize],
    proof: &DeepProof,
    binding: &Context,
    plans: &OpeningPlans,
    mut authenticate_round: impl FnMut(usize, Oracle, &[Digest]) -> Result<usize>,
) -> Result<(usize, usize, usize)> {
    let mut domain = geometry.domain();
    let mut known = Vec::with_capacity(QUERY_COUNT);
    let composition = composition.for_challenge(lambda)?;
    for (ordinal, &index) in queries.iter().enumerate() {
        let pair = &proof.quotients[ordinal];
        let value = composition
            .base_value_at(
                domain.point(index),
                &proof.rows[ordinal].values,
                &[pair.low, pair.high],
            )?
            .mul(lambda)
            .add(pair.composition_mask);
        known.push((index, value));
    }
    let mut checks = 0;
    let mut leaves = 0;
    let mut parents = 0;
    for (round, &arity) in FRI_ARITIES.iter().enumerate() {
        let next_len = FRI_LENGTHS[round + 1];
        let fold = FriFoldPlan::new(arity, domain.coset_generator(next_len))?;
        let oracle = Oracle::Fri(u8::try_from(round).expect("five rounds"));
        let mut digests = Vec::with_capacity(plans.round_indices[round].len());
        let mut next = Vec::with_capacity(plans.round_indices[round].len());
        for group in &proof.rounds[round].groups {
            let group_index = group.index as usize;
            let first = known
                .iter()
                .find(|(index, _)| index % next_len == group_index)
                .ok_or_else(|| shape("compact FRI group has no incoming edge"))?;
            let omitted = plans.omitted_coordinate(round, group_index)?;
            if first.0 / next_len != omitted {
                return Err(shape(
                    "compact FRI omission differs from canonical incoming index",
                ));
            }
            let full = group.values.expand(omitted, first.1)?;
            for &(index, value) in &known {
                if index % next_len == group_index {
                    if full[index / next_len] != value {
                        return Err(shape(
                            "DEEP composition or folded value differs from its authenticated fiber",
                        ));
                    }
                    checks += 1;
                }
            }
            let mut bytes = [0; 16 * F::BYTES];
            for (target, value) in bytes
                .as_chunks_mut::<{ F::BYTES }>()
                .0
                .iter_mut()
                .zip(&full[..arity])
            {
                target.copy_from_slice(&value.to_le_bytes());
            }
            digests.push(
                binding
                    .hash_leaf(oracle, group.index, &bytes[..arity * F::BYTES])
                    .map_err(binding_error)?,
            );
            next.push((
                group_index,
                fold.fold_coset(&full[..arity], betas[round], domain.point(group_index))?,
            ));
        }
        parents += authenticate_round(round, oracle, &digests)?;
        leaves += digests.len();
        known = next;
        domain = domain.folded(arity);
    }
    check_terminal_degree(domain, &proof.terminal)?;
    for (index, value) in known {
        if proof.terminal[index] != value {
            return Err(shape(
                "DEEP final folded value differs from its authenticated terminal",
            ));
        }
    }
    Ok((checks, leaves, parents))
}"""),
    "check": (ENGINE, "#[allow(clippy::too_many_arguments, reason = )] fn check_chains(", None, """#[allow(
    clippy::too_many_arguments,
    reason = "all authenticated protocol owners are explicit"
)]
fn check_chains(
    geometry: &DeepGeometry,
    composition: &DeepComposition,
    lambda: F,
    betas: &[F; 5],
    queries: &[usize],
    proof: &DeepProof,
    binding: &Context,
    plans: &OpeningPlans,
) -> Result<(usize, usize, usize)> {
    walk_chains(
        geometry,
        composition,
        lambda,
        betas,
        queries,
        proof,
        binding,
        plans,
        |round, oracle, digests| {
            verify_tree(
                binding,
                oracle,
                &plans.rounds[round],
                proof.fri_roots[round],
                digests,
                &proof.rounds[round].siblings,
            )
        },
    )
}"""),
    "degree": (ENGINE, "fn check_terminal_degree(", None, """fn check_terminal_degree(domain: super::FriDomain, terminal: &[F]) -> Result<()> {
    if !domain.evaluations_have_degree_below(terminal, FRI_DEGREES[5])? {
        return Err(shape(
            "DEEP terminal does not represent a degree-below-two polynomial",
        ));
    }
    Ok(())
}"""),
    "omitted": (PROOF, "pub(super) fn omitted_coordinate(", 'OpeningPlans', """pub(super) fn omitted_coordinate(&self, round: usize, group: usize) -> Result<usize> {
    let incoming = if round == 0 {
        self.initial.queried_indices()
    } else {
        self.round_indices
            .get(round - 1)
            .ok_or_else(|| shape("FRI round outside fixed geometry"))?
    };
    let next = *GROUP_LEAVES
        .get(round)
        .ok_or_else(|| shape("FRI round outside fixed geometry"))?;
    incoming
        .iter()
        .find(|&&index| index % next == group)
        .map(|index| index / next)
        .ok_or_else(|| shape("FRI group has no incoming known coordinate"))
}"""),
    "plans": (PROOF, "pub(super) fn new(queries:", 'OpeningPlans', """pub(super) fn new(queries: &[usize]) -> Result<Self> {
    if queries.len() != QUERY_COUNT {
        return Err(shape("DEEP proof needs exactly 77 initial query positions"));
    }
    let initial = plan(LDE_ROWS, queries)?;
    let mut current = queries.to_vec();
    let round_indices = core::array::from_fn(|round| {
        current = current
            .iter()
            .map(|index| index % GROUP_LEAVES[round])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        current.clone()
    });
    let rounds = round_indices
        .iter()
        .enumerate()
        .map(|(round, indices)| plan(GROUP_LEAVES[round], indices))
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .expect("five fixed rounds");
    Ok(Self {
        initial,
        round_indices,
        rounds,
        terminal: plan(1, &[0])?,
    })
}"""),
    "release": (PROOF, "pub(super) fn plans_for(", 'DecodedProof', """pub(super) fn plans_for(&self, queries: &[u32]) -> Result<&OpeningPlans> {
    exact_indices(
        queries.iter().copied(),
        self.plans.initial.queried_indices(),
    )?;
    Ok(&self.plans)
}"""),
    "exact": (PROOF, "fn exact_indices(", None, """fn exact_indices(actual: impl Iterator<Item = u32>, expected: &[usize]) -> Result<()> {
    if !actual
        .map(|index| index as usize)
        .eq(expected.iter().copied())
    {
        return Err(shape(
            "DEEP opening positions differ from the exact derived query set",
        ));
    }
    Ok(())
}"""),
    "expand": (FIBER, "pub(in crate::backend) fn expand(", 'FriValues', """pub(in crate::backend) fn expand(&self, omitted: usize, known: Fp4) -> Result<[Fp4; 16]> {
    if omitted >= self.arity() {
        return Err(shape("compact FRI omitted coordinate outside arity"));
    }
    let mut full = [Fp4::ZERO; 16];
    for (i, value) in full.iter_mut().take(self.arity()).enumerate() {
        *value = if i == omitted {
            known
        } else {
            self[if i < omitted { i } else { i - 1 }]
        };
    }
    Ok(full)
}"""),
    "arity": (FIBER, "pub(in crate::backend) const fn arity(", 'FriValues', """pub(in crate::backend) const fn arity(&self) -> usize {
    match self {
        Self::Four(_) => 4,
        Self::Eight(_) => 8,
        Self::Sixteen(_) => 16,
    }
}"""),
}

RULES = Template("""def shape : List (Nat × Nat) := $shape

def omitted (width g : Nat) (known : Samples F) :=
  ((known.map Prod.fst).find? (fun i => i % width == g)).map (· / width)

def reconstruct (r : Frame F) (known : Samples F) (g : Nat) : List F :=
  match firstEdge r.width g known, omitted r.width g known with
  | some e, some j =>
    if e.1 / r.width = j ∧ j < r.arity ∧ (r.payload g).length+1 = r.arity then
      (r.payload g).insertIdx j e.2
    else []
  | _, _ => []

def checkGroup (r : Frame F) (known : Samples F) (g : Nat) : Bool :=
  let full := reconstruct r known g
  (full.length == r.arity) && known.all (fun e =>
    if e.1 % r.width == g then decide (full[e.1/r.width]? = some e.2) else true)

def layer (r : Frame F) (known : Samples F) :=
  decide (0 < r.width ∧ 0 < r.arity ∧ r.indices = groups r.width known) &&
    r.indices.all (checkGroup r known) &&
    r.authenticate (leaves r.indices (reconstruct r known))

def walk (terminal : List F) (degree : Bool) : List (Frame F) → Samples F → Bool
  | [], known => degree && known.all fun e => decide (terminal[e.1]? = some e.2)
  | r::rs, known =>
    layer r known &&
      walk terminal degree rs (advance r.toRound r.indices (reconstruct r known))

def check (c : Chain F) (qs : List Nat) :=
  decide (c.frames.map (fun r => (r.width,r.arity)) = shape ∧ c.terminal.length = $terminal) &&
    walk c.terminal c.degree c.frames (qs.map fun i => (i,c.valueAt i))
""")


TERMINAL_RULES = Template("""def generator (K : Type) [Field K] : K :=
  $arities.foldl (fun g (arity : Nat) => g^arity)
    ((($root : Nat) : K) ^ (2^(23-Nat.log2 $rows) : Nat))

def loop (xs : List K) (scale step : K) : Nat → K → Bool
  | 0, _ => true
  | count+1, freq =>
    let pair := xs.foldl (fun p v => (p.1 + v*p.2,p.2*freq)) ((0,1) : K × K)
    if pair.1 * scale ≠ 0 then false else loop xs scale step count (freq*step)

def run (xs : List K) : Bool :=
  if xs.length = $terminal then
    let n := xs.length
    let bound := $bound
    if n = 0 ∨ 2^n.log2 ≠ n ∨ bound = 0 ∨ bound > n then false else
      let step := (generator K)⁻¹
      loop xs (n:K)⁻¹ step (n-bound) (step^bound)
  else false
""")


def sources() -> dict[str, str]:
    """Load each Rust owner used by the chain projection."""
    return {path: (SRC / path).read_text(encoding="utf-8")
            for path in (ENGINE, PROOF, FIBER, GEOMETRY, BACKEND)}


def projections(files: dict[str, str]) -> tuple[str, str]:
    """Specialize the walk and terminal scan to the same Rust geometry."""
    code = {path: _source_code(s) for path, s in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern

    def constant(path: str, name: str, kind: str) -> str:
        prefix = f"pub(super) const {name}: {kind} ="
        hit = _declaration(code[path], prefix, None, path)
        end = code[path].index(";", hit.end())
        actual[name] = files[path][hit.start():end+1]
        return code[path][hit.end():end].strip()

    def numbers(name: str, n: int) -> list[int]:
        kind = f"[usize; {n}]"
        text = constant(GEOMETRY, name, kind)
        if not text.startswith("[") or not text.endswith("]"):
            raise ValueError(f"{name} needs a fixed array")
        values = [x.strip() for x in text[1:-1].split(",")]
        if len(values) != n or not all(re.fullmatch(r"[1-9][0-9_]{0,12}", x) for x in values):
            raise ValueError(f"{name} needs {n} positive integer literals")
        expected[name] = f"pub(super) const {name}: {kind} = [{','.join(values)}];"
        return [int(x) for x in values]

    arities = numbers("FRI_ARITIES", 5)
    lengths = numbers("FRI_LENGTHS", 6)
    degrees = numbers("FRI_DEGREES", 6)
    rows = constant(GEOMETRY, "LDE_ROWS", "usize")
    root = constant(GEOMETRY, "LDE_ROOT", "u64")
    if not re.fullmatch(r"[1-9][0-9_]{0,12}", rows) or int(rows) != lengths[0] or int(rows) != 2**23:
        raise ValueError("unsupported q77 initial domain")
    if not re.fullmatch(r"0x[0-9A-Fa-f_]{1,24}", root) or not 0 < int(root, 16) < 2**64:
        raise ValueError("unsupported q77 root literal")
    expected["LDE_ROWS"] = f"pub(super) const LDE_ROWS: usize = {rows};"
    expected["LDE_ROOT"] = f"pub(super) const LDE_ROOT: u64 = {root};"
    constant(PROOF, "GROUP_LEAVES", "[usize; 5]")
    expected["GROUP_LEAVES"] = """pub(super) const GROUP_LEAVES: [usize; 5] =
        [FRI_LENGTHS[1], FRI_LENGTHS[2], FRI_LENGTHS[3], FRI_LENGTHS[4], FRI_LENGTHS[5],];"""
    constant(PROOF, "TERMINAL_VALUES", "usize")
    expected["TERMINAL_VALUES"] = "pub(super) const TERMINAL_VALUES: usize = FRI_LENGTHS[5];"
    match_rust_tokens(actual, expected, ROOT)
    if any(a not in (4, 8, 16) or a * lengths[i+1] != lengths[i] for i, a in enumerate(arities)):
        raise ValueError("inconsistent FRI lengths and arities")
    pairs = ",".join(f"({w},{a})" for w, a in zip(lengths[1:], arities, strict=True))
    walk = RULES.substitute(shape=f"[{pairs}]", terminal=lengths[-1])
    terminal = TERMINAL_RULES.substitute(
        arities="[" + ",".join(map(str, arities)) + "]",
        root=hex(int(root, 16)), rows=int(rows), terminal=lengths[-1], bound=degrees[-1])
    return walk, terminal


def translate(files: dict[str, str]) -> str:
    """Return the walk projection for the source inspection command."""
    return projections(files)[0]


def check(files: dict[str, str], lean: str, terminal: str | None = None) -> None:
    """Compare both translated programs with the kernel-checked definitions."""
    if terminal is None:
        terminal = TERMINAL.read_text(encoding="utf-8")
    walk, scan = projections(files)
    if lean.count(BEGIN) != 1 or lean.count(END) != 1:
        raise ValueError("missing or duplicated walk projection")
    if lean.split(BEGIN)[1].split(END)[0] != walk:
        raise ValueError("Rust walk differs from WalkRefinement.lean")
    if terminal.count(BEGIN_TERMINAL) != 1 or terminal.count(END_TERMINAL) != 1:
        raise ValueError("missing or duplicated terminal projection")
    if terminal.split(BEGIN_TERMINAL)[1].split(END_TERMINAL)[0] != scan:
        raise ValueError("Rust degree scan differs from TerminalSource.lean")


def main() -> None:
    """Check the projection or print an updated program for review."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--print", action="store_true")
    mode.add_argument("--print-terminal", action="store_true")
    args = parser.parse_args()
    try:
        if args.print:
            print(translate(sources()), end="")
        elif args.print_terminal:
            print(projections(sources())[1], end="")
        else:
            check(sources(), LEAN.read_text(encoding="utf-8"))
            print("Matched walk_chains, group expansion, five domain folds and the nested terminal degree scan.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()

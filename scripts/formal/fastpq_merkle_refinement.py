#!/usr/bin/env python3
"""Check the q77 Merkle callback projection and specialize its Lean definitions.

The projection covers successful executions from the preflighted, typed
openings to the ordered sibling array and the parent callbacks. The worker
schedule can interleave callbacks within a level. Digest values, context
and payload encoding are supplied by the typed model. The Lean theorem
covers every positive chunk width, including a partial final chunk.
"""

import argparse
from pathlib import Path
import re
from string import Template

from fastpq_walk_refinement import FUNCTIONS as WALK
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "crates/fastpq_prover/src/backend"
LEAN = ROOT / "formal/lean/Fastpq/Security/MerkleExecution.lean"
ENGINE = "deep_engine.rs"
PROOF = "deep_proof.rs"
BINDING = "deep_binding.rs"
MERKLE = "merkle_multiproof.rs"
GEOMETRY = "deep_geometry.rs"

# Reuse the exact grouped-opening and preflight dispatch from the walk check.
# Each remaining pattern recognizes the complete owner including early exits.
FUNCTIONS = {
    **{name: WALK[name] for name in ("plans", "release", "exact", "walk", "check")},
    "plan": (PROOF, "fn plan(leaves:", None, """fn plan(leaves: usize, indices: &[usize]) -> Result<MultiproofPlan> {
    let depth = (leaves.ilog2() as usize).max(1);
    MultiproofPlan::new(
        leaves,
        indices,
        MultiproofLimits {
            max_depth: $depth,
            max_queried_leaves: QUERY_COUNT,
            max_siblings: QUERY_COUNT * depth,
            max_parent_hashes: QUERY_COUNT * depth,
        },
    )
}"""),
    "preflight": (PROOF, "pub(super) fn preflight(", None, """pub(super) fn preflight(proof: &DeepProof, queries: &[usize]) -> Result<OpeningPlans> {
    if proof.fri_roots.len() != FRI_LENGTHS.len() || proof.rounds.len() != ARITIES.len() {
        return Err(shape(
            "DEEP proof has another FRI commitment or round count",
        ));
    }
    canonical(
        &proof.ood.current,
        COMMITTED_COLUMN_COUNT,
        "deep_ood_current",
    )?;
    canonical(&proof.ood.next, COMMITTED_COLUMN_COUNT, "deep_ood_next")?;
    canonical(&proof.ood.quotient, 2, "deep_ood_quotient")?;
    canonical(&proof.terminal, TERMINAL_VALUES, "deep_terminal")?;
    let plans = OpeningPlans::new(queries)?;
    exact_indices(proof.rows.iter().map(|row| row.index), queries)?;
    exact_indices(proof.quotients.iter().map(|row| row.index), queries)?;
    for row in &proof.rows {
        row.values.validate()?;
    }
    for row in &proof.quotients {
        row.low
            .validate("deep_quotient_low", &[row.index as usize])?;
        row.high
            .validate("deep_quotient_high", &[row.index as usize])?;
        row.composition_mask
            .validate("deep_composition_mask", &[row.index as usize])?;
    }
    if proof.row_siblings.len() != plans.initial.work().siblings
        || proof.quotient_siblings.len() != plans.initial.work().siblings
    {
        return Err(shape("DEEP initial frontier is not minimal and exact"));
    }
    for (round, proof_round) in proof.rounds.iter().enumerate() {
        exact_indices(
            proof_round.groups.iter().map(|group| group.index),
            &plans.round_indices[round],
        )?;
        if proof_round.siblings.len() != plans.rounds[round].work().siblings {
            return Err(shape("DEEP FRI frontier is not minimal and exact"));
        }
        for group in &proof_round.groups {
            if group.values.arity() != ARITIES[round] {
                return Err(shape("compact FRI fiber arity differs from fixed round"));
            }
            canonical(&group.values, ARITIES[round] - 1, "deep_fri_group")?;
        }
    }
    Ok(plans)
}"""),
    "authenticate": (ENGINE, "fn authenticate(", None, """fn authenticate(
    binding: &Context,
    proof: &DeepProof,
    plans: &OpeningPlans,
) -> Result<(usize, usize)> {
    let rows = proof
        .rows
        .iter()
        .map(|row| {
            let bytes: Vec<_> = row
                .values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect();
            binding
                .hash_leaf(Oracle::Row, row.index, &bytes)
                .map_err(binding_error)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut parents = verify_tree(
        binding,
        Oracle::Row,
        &plans.initial,
        proof.row_root,
        &rows,
        &proof.row_siblings,
    )?;
    let pairs = proof
        .quotients
        .iter()
        .map(|pair| {
            let mut bytes = [0_u8; 96];
            bytes[..32].copy_from_slice(&pair.low.to_le_bytes());
            bytes[32..64].copy_from_slice(&pair.high.to_le_bytes());
            bytes[64..].copy_from_slice(&pair.composition_mask.to_le_bytes());
            binding
                .hash_leaf(Oracle::QuotientAndMask, pair.index, &bytes)
                .map_err(binding_error)
        })
        .collect::<Result<Vec<_>>>()?;
    parents += verify_tree(
        binding,
        Oracle::QuotientAndMask,
        &plans.initial,
        proof.quotient_root,
        &pairs,
        &proof.quotient_siblings,
    )?;
    let leaves = rows.len() + pairs.len();
    let terminal: Vec<_> = proof
        .terminal
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let terminal_leaf = binding
        .hash_leaf(Oracle::Terminal, 0, &terminal)
        .map_err(binding_error)?;
    parents += verify_tree(
        binding,
        Oracle::Terminal,
        &plans.terminal,
        proof.fri_roots[5],
        &[terminal_leaf],
        &[],
    )?;
    Ok((leaves + 1, parents))
}"""),
    "tree": (ENGINE, "fn verify_tree(", None, """fn verify_tree(
    binding: &Context,
    oracle: Oracle,
    plan: &MultiproofPlan,
    root: WireDigest,
    leaves: &[Digest],
    siblings: &[WireDigest],
) -> Result<usize> {
    let siblings: Vec<_> = siblings.iter().map(|value| value.as_fastpq()).collect();
    let work = plan.verify_parallel_with(
        root.as_fastpq(),
        leaves,
        &siblings,
        |level, index, left, right| {
            let level =
                u32::try_from(level).map_err(|_| shape("DEEP Merkle parent level exceeds u32"))?;
            let index =
                u32::try_from(index).map_err(|_| shape("DEEP Merkle parent index exceeds u32"))?;
            binding
                .hash_parent(oracle, level, index, left, right)
                .map_err(binding_error)
        },
    )?;
    Ok(work.parent_hashes)
}"""),
    "shape": (BINDING, "pub(super) fn shape(self)", 'Oracle', """pub(super) fn shape(self) -> Result<(u8, u8, usize, usize)> {
        match self {
            Self::Row => Ok((1, 0, LDE_ROWS, COMMITTED_COLUMN_COUNT * 8)),
            Self::QuotientAndMask => Ok((3, 0, LDE_ROWS, 3 * F::BYTES)),
            Self::Fri(round @ 0..=4) => {
                let i = usize::from(round);
                Ok((4, round, FRI_LENGTHS[i + 1], FRI_ARITIES[i] * F::BYTES))
            }
            Self::Terminal => Ok((4, 5, 1, FRI_LENGTHS[5] * F::BYTES)),
            Self::Fri(_) => Err(BindingError::Shape),
        }
    }"""),
    "hash_leaf": (BINDING, "pub(super) fn hash_leaf(", 'Context', """pub(super) fn hash_leaf(&self, oracle: Oracle, index: u32, payload: &[u8]) -> Result<Digest> {
        Ok(self
            .framing
            .hash_frame(&self.leaf_frame(oracle, index, payload)?)?)
    }"""),
    "frame": (BINDING, "fn leaf_frame<", 'Context', """fn leaf_frame<'a>(&self, oracle: Oracle, index: u32, payload: &'a [u8]) -> Result<Frame<'a>> {
        let (tag, round, leaves, bytes) = oracle.shape()?;
        if index as usize >= leaves || payload.len() != bytes || !canonical_words(payload) {
            return Err(BindingError::Shape);
        }
        Ok(self.framing.frame(
            1,
            tag,
            round,
            0,
            index,
            Digest::BYTES,
            BodyFields::One(payload),
        ))
    }"""),
    "hash_parent": (BINDING, "pub(super) fn hash_parent(", 'Context', """pub(super) fn hash_parent(
        &self,
        oracle: Oracle,
        level: u32,
        index: u32,
        left: Digest,
        right: Digest,
    ) -> Result<Digest> {
        let (tag, round, leaves, _) = oracle.shape()?;
        if level == 0
            || level > leaves.ilog2().max(1)
            || index as usize >= (leaves >> level).max(1)
            || (leaves == 1 && left != right)
        {
            return Err(BindingError::Shape);
        }
        Ok(self.framing.hash_frame(&self.framing.frame(
            2,
            tag,
            round,
            level,
            index,
            Digest::BYTES,
            BodyFields::Two(&left.into_bytes(), &right.into_bytes()),
        ))?)
    }"""),
    "canonical": (BINDING, "fn canonical_words(", None, """fn canonical_words(bytes: &[u8]) -> bool {
    bytes.len().is_multiple_of(8)
        && bytes
            .as_chunks::<8>()
            .0
            .iter()
            .all(|word| u64::from_le_bytes(*word) < MODULUS)
}"""),
    "new": (MERKLE, "pub(super) fn new(", 'MultiproofPlan', """pub(super) fn new(
        leaf_count: usize,
        indices: &[usize],
        limits: MultiproofLimits,
    ) -> Result<Self> {
        if !leaf_count.is_power_of_two() || indices.is_empty() {
            return Err(shape(
                "multiproof requires a power-of-two tree and nonempty queries",
            ));
        }
        let depth = (leaf_count.trailing_zeros() as usize).max(1);
        check_limit("max_multiproof_depth", depth, limits.max_depth)?;
        check_limit(
            "max_multiproof_queries",
            indices.len(),
            limits.max_queried_leaves,
        )?;
        for (position, &index) in indices.iter().enumerate() {
            if index >= leaf_count {
                return Err(Error::QueryIndexOutOfRange {
                    index,
                    len: leaf_count,
                });
            }
            if position != 0 && indices[position - 1] >= index {
                return Err(shape("multiproof queries must be sorted and unique"));
            }
        }
        let mut current = reserved(indices.len())?;
        current.extend_from_slice(indices);
        let mut siblings = Vec::new();
        let mut parent_hashes = 0_usize;
        if leaf_count == 1 {
            parent_hashes = 1;
            check_limit(
                "max_multiproof_parent_hashes",
                parent_hashes,
                limits.max_parent_hashes,
            )?;
        } else {
            for level in 0..depth {
                let mut next = reserved(current.len())?;
                let mut position = 0;
                while position < current.len() {
                    let index = current[position];
                    let paired = index.is_multiple_of(2)
                        && current.get(position + 1).copied() == Some(index + 1);
                    if !paired {
                        let count = siblings
                            .len()
                            .checked_add(1)
                            .ok_or_else(|| shape("multiproof sibling count overflow"))?;
                        check_limit("max_multiproof_siblings", count, limits.max_siblings)?;
                        siblings
                            .try_reserve(1)
                            .map_err(|_| shape("multiproof sibling allocation failed"))?;
                        siblings.push(SiblingPosition {
                            level,
                            index: index ^ $sibling,
                        });
                    }
                    parent_hashes = parent_hashes
                        .checked_add(1)
                        .ok_or_else(|| shape("multiproof parent count overflow"))?;
                    check_limit(
                        "max_multiproof_parent_hashes",
                        parent_hashes,
                        limits.max_parent_hashes,
                    )?;
                    next.push(index / 2);
                    position += if paired { 2 } else { 1 };
                }
                current = next;
            }
        }
        let mut owned_indices = reserved(indices.len())?;
        owned_indices.extend_from_slice(indices);
        let work = MultiproofWork {
            queried_leaves: indices.len(),
            siblings: siblings.len(),
            parent_hashes,
            max_frontier_width: indices.len(),
        };
        Ok(Self {
            leaf_count,
            depth,
            indices: owned_indices,
            siblings,
            work,
        })
    }"""),
    "work": (MERKLE, "pub(super) const fn work(", 'MultiproofPlan', """pub(super) const fn work(&self) -> MultiproofWork {
        self.work
    }"""),
    "queries": (MERKLE, "pub(super) fn queried_indices(", 'MultiproofPlan', """pub(super) fn queried_indices(&self) -> &[usize] {
        &self.indices
    }"""),
    "verify": (MERKLE, "pub(super) fn verify_with<", 'MultiproofPlan', """pub(super) fn verify_with<D: Copy + Eq + Default + Zeroize>(
        &self,
        root: D,
        leaves: &[D],
        siblings: &[D],
        hash: impl FnMut(usize, usize, D, D) -> Result<D>,
    ) -> Result<MultiproofWork> {
        let computed = self.reconstruct(leaves, siblings, hash)?;
        if computed != root {
            return Err(Error::QueryMerklePathMismatch { index: 0 });
        }
        Ok(self.work)
    }"""),
    "parallel": (MERKLE, "pub(super) fn verify_parallel_with<", 'MultiproofPlan', """pub(super) fn verify_parallel_with<D: Copy + Eq + Default + Zeroize + Send + Sync>(
        &self,
        root: D,
        leaves: &[D],
        siblings: &[D],
        hash: impl Fn(usize, usize, D, D) -> Result<D> + Sync,
    ) -> Result<MultiproofWork> {
        use rayon::prelude::*;

        if leaves.len() != self.indices.len() || siblings.len() != self.siblings.len() {
            return Err(shape("multiproof leaf or sibling count mismatch"));
        }
        let workers = rayon::current_num_threads().min(MAX_PARALLEL_PARENT_JOBS);
        if workers == 1 || self.indices.len() < MAX_PARALLEL_PARENT_JOBS {
            return self.verify_with(root, leaves, siblings, hash);
        }
        let mut current = DigestFrontier::reserved(self.indices.len())?;
        current.extend(self.indices.iter().copied().zip(leaves.iter().copied()));
        let mut consumed = 0;
        for level in 0..self.depth {
            let mut next = DigestFrontier::reserved(current.len())?;
            let level_siblings = consumed;
            let mut position = 0;
            while position < current.len() {
                let index = current[position].0;
                let paired = index.is_multiple_of(2)
                    && current.get(position + 1).map(|node| node.0) == Some(index + 1);
                next.push((position, D::default()));
                position += if paired { 2 } else { 1 };
                consumed += usize::from(!paired);
            }
            let jobs = if next.len() < MAX_PARALLEL_PARENT_JOBS {
                1
            } else {
                workers
            };
            let chunk_width = next.len().div_ceil(jobs);
            let job_count = next.len().div_ceil(chunk_width);
            let hash_chunk = |ordinal: usize, output: &mut [(usize, D)]| -> Result<()> {
                let mut position = output[0].0;
                let first_parent = ordinal * chunk_width;
                let paired_before = position - first_parent;
                let mut sibling = level_siblings + (first_parent - paired_before);
                for node in output {
                    let (index, value) = current[position];
                    let paired = index.is_multiple_of(2)
                        && current.get(position + 1).map(|node| node.0) == Some(index + 1);
                    let (left, right) = if paired {
                        (value, current[position + 1].1)
                    } else {
                        let other = siblings[sibling];
                        sibling += 1;
                        if index.is_multiple_of(2) {
                            (value, other)
                        } else {
                            (other, value)
                        }
                    };
                    *node = (index / 2, hash(level + 1, index / 2, left, right)?);
                    position += if paired { 2 } else { 1 };
                }
                Ok(())
            };
            if job_count == 1 {
                hash_chunk(0, &mut next)?;
            } else {
                let mut results: [Result<()>; MAX_PARALLEL_PARENT_JOBS] =
                    core::array::from_fn(|_| Ok(()));
                next.par_chunks_mut(chunk_width)
                    .enumerate()
                    .zip(results[..job_count].par_iter_mut())
                    .for_each(|((ordinal, output), result)| {
                        *result = hash_chunk(ordinal, output);
                    });
                for result in results.into_iter().take(job_count) {
                    result?;
                }
            }
            current = next;
        }
        if consumed != siblings.len() || current.len() != 1 || current[0].0 != 0 {
            return Err(shape(
                "multiproof frontier did not terminate at the unique root",
            ));
        }
        if current[0].1 != root {
            return Err(Error::QueryMerklePathMismatch { index: 0 });
        }
        Ok(self.work)
    }"""),
    "serial": (MERKLE, "fn reconstruct<", 'MultiproofPlan', """fn reconstruct<D: Copy + Eq + Default + Zeroize>(
        &self,
        leaves: &[D],
        siblings: &[D],
        mut hash: impl FnMut(usize, usize, D, D) -> Result<D>,
    ) -> Result<D> {
        if leaves.len() != self.indices.len() || siblings.len() != self.siblings.len() {
            return Err(shape("multiproof leaf or sibling count mismatch"));
        }
        if self.leaf_count == 1 {
            return hash(1, 0, leaves[0], leaves[0]);
        }
        let mut current = DigestFrontier::reserved(self.indices.len())?;
        current.extend(self.indices.iter().copied().zip(leaves.iter().copied()));
        let mut consumed = 0;
        for level in 0..self.depth {
            let mut next = DigestFrontier::reserved(current.len())?;
            let mut position = 0;
            while position < current.len() {
                let (index, value) = current[position];
                let paired = index.is_multiple_of(2)
                    && current.get(position + 1).map(|node| node.0) == Some(index + 1);
                let (left, right) = if paired {
                    (value, current[position + 1].1)
                } else {
                    let sibling = siblings[consumed];
                    consumed += 1;
                    if index.is_multiple_of(2) {
                        (value, sibling)
                    } else {
                        (sibling, value)
                    }
                };
                next.push((index / 2, hash(level + 1, index / 2, left, right)?));
                position += if paired { 2 } else { 1 };
            }
            current = next;
        }
        if consumed != siblings.len() || current.len() != 1 || current[0].0 != 0 {
            return Err(shape(
                "multiproof frontier did not terminate at the unique root",
            ));
        }
        Ok(current[0].1)
    }"""),
}

SCAN = Template("""def jobs : List Nat → List Job
  | [] => []
  | [i] => [⟨i,false⟩]
  | i::j::xs => if i%2 = 0 ∧ j = i+1 then ⟨i,true⟩ :: jobs xs
      else ⟨i,false⟩ :: jobs (j::xs)

def position (js : List Job) : Nat := (js.map fun j => if j.paired then 2 else 1).sum

def siblings (js : List Job) : List Nat :=
  js.filterMap fun j => if j.paired then none else some (t.digest level (j.index ^^^ $sibling))

def offset (base first pos : Nat) : Nat := base + (first - (pos - first))

def cell (i left right : Nat) : Cell :=
  (.parent ctx (t.pos (level+1) (i/2)) left right,t.digest (level+1) (i/2))

def chunk : List Job → List Nat → Option Table
  | [], _ => some []
  | ⟨i,true⟩::js, ss =>
    (chunk js ss).map ((cell ctx t level i (t.digest level i) (t.digest level (i+1))) :: ·)
  | ⟨_,false⟩::_, [] => none
  | ⟨i,false⟩::js, s::ss =>
    let d := t.digest level i
    let c := if i%2 = 0 then cell ctx t level i d s else cell ctx t level i s d
    (chunk js ss).map (c :: ·)

def schedule (base : Nat) (stream : List Nat) (width : Nat) :
    Nat → List Job → List Job → Option (List Table)
  | _, _, [] => some []
  | ordinal, prior, j::js => do
    let first := ordinal * (width + 1)
    let ss := stream.drop (offset base first (position prior))
    let batch := j :: js.take width
    let out ← chunk ctx t level batch ss
    let rest ← schedule base stream width (ordinal+1) (prior ++ batch) (js.drop width)
    return out :: rest
termination_by _ _ js => js.length
decreasing_by simp; omega
""")

AUTHENTICATION = Template("""inductive Layers (ts : Nat → VerifierLog.Tree) :
    Nat → List (QueryPaths.Frame F) → Table → Prop
  | done {i} : Layers ts i [] []
  | step {i r rs d rest}
      (auth : Opening ctx (ts i) r.width.log2 r.indices d)
      (next : Layers ts (i+1) rs rest) : Layers ts i (r::rs) (d ++ rest)

/-- The terminal uses the serial single-leaf special case. -/
def duplicate : Table :=
  [leaf ctx t 0,cell ctx t 0 0 (t.digest 0 0) (t.digest 0 0)]

def Execution (s : VerifierLog.Attempt F) (a : Receipt) (d : Table) : Prop :=
  ∃ rows pairs rounds,
    Opening s.context s.trees.row $depth a.queries rows ∧
    Opening s.context s.trees.quotient $depth a.queries pairs ∧
    Layers s.context s.trees.fri 0 s.chain.frames rounds ∧
    d = links s.context s.proof.oodPayload a.prior.links ++
      [(draw s.context a.prior.links,a.final)] ++ rows ++ pairs ++
      duplicate s.context s.trees.last ++ rounds
""")


def sources() -> dict[str, str]:
    """Read both reconstruction paths, the binding and their q77 callers."""
    return {p: (SRC / p).read_text(encoding="utf-8")
            for p in (ENGINE, PROOF, BINDING, MERKLE, GEOMETRY)}


def translate(files: dict[str, str]) -> dict[str, str]:
    """Recognize the fixed owner bodies and extract the depth and sibling selector."""
    code = {path: _source_code(text) for path, text in files.items()}
    actual, expected = {}, {}
    for key, (path, tag, owner, pattern) in FUNCTIONS.items():
        actual[key] = read_body(files[path], code[path], tag, owner, path)
        expected[key] = pattern

    def constant(path: str, tag: str) -> int:
        hit = _declaration(code[path], tag, None, path)
        end = code[path].index(";", hit.end())
        digits = code[path][hit.end():end].strip()
        if not re.fullmatch(r"[1-9][0-9_]{0,12}", digits):
            raise ValueError(f"expected a positive usize literal in {tag}")
        key = tag.split(":")[0].split()[-1]
        actual[key] = files[path][hit.start():end + 1]
        expected[key] = f"{tag} {digits};"
        return int(digits)

    leaves = constant(GEOMETRY, "pub(super) const LDE_ROWS: usize =")
    workers = constant(MERKLE, "const MAX_PARALLEL_PARENT_JOBS: usize =")
    if workers != 32:
        raise ValueError("unsupported worker cap for the fixed-size job array")
    if leaves < 2 or leaves > 2**32 or leaves & (leaves - 1):
        raise ValueError("expected a power-of-two initial tree with u32 coordinates")
    depth = leaves.bit_length() - 1
    expected["plan"] = Template(expected["plan"]).substitute(depth=depth)
    sibling = re.search(r"\bindex\s*:\s*index\s*\^\s*([1-9][0-9]{0,8})\s*,",
                        _source_code(actual["new"]))
    if not sibling:
        raise ValueError("expected a fixed sibling selector")
    expected["new"] = Template(expected["new"]).substitute(sibling=sibling[1])
    # Check every Rust token after substituting the extracted literals.
    # This includes the pairing condition, chunk start arithmetic, order
    # of hash arguments, terminal duplication and exact preflight checks.
    match_rust_tokens(actual, expected, ROOT)
    return {"scan": SCAN.substitute(sibling=sibling[1]),
            "authentication": AUTHENTICATION.substitute(depth=depth)}


def check(files: dict[str, str], lean: str) -> None:
    """Compare both translated regions with the definitions in MerkleExecution."""
    for name, program in translate(files).items():
        begin, end = f"-- Begin translated {name}.\n", f"-- End translated {name}."
        if lean.count(begin) != 1 or lean.count(end) != 1:
            raise ValueError(f"missing or duplicated {name} projection")
        if lean.split(begin)[1].split(end)[0] != program:
            raise ValueError(f"Rust {name} differs from MerkleExecution.lean")


def main() -> None:
    """Check the recognized projection or display the two translated regions."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--print", action="store_true")
    args = parser.parse_args()
    try:
        files = sources()
        if args.print:
            for name, program in translate(files).items():
                print(f"-- Begin translated {name}.\n{program}-- End translated {name}.")
        else:
            check(files, LEAN.read_text(encoding="utf-8"))
            print("Matched q77 preflight, leaf and parent framing, serial and parallel Merkle callbacks.")
    except ValueError as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()

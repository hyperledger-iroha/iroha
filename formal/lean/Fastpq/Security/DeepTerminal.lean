import Fastpq.Security.DeepReader
import Fastpq.Security.WalkRefinement
import Fastpq.RadixTransform

/-! Terminal degree from the q77 verifier's nested inverse Fourier scan.
The inner loop updates the coefficient and twiddle in list order. The
outer loop starts at frequency two and stops on the first nonzero result.
The same 128 decoded entries feed the terminal comparisons and this test. -/

-- Rust: crates/fastpq_prover/src/backend.rs::fn evaluations_have_degree_below(
-- Rust: crates/fastpq_prover/src/backend.rs::fn folded(self, arity:
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:

namespace Fastpq.Security.DeepTerminal
open Lean.Grind Algebra.Terminal
open DeepReader (Keys Decoders Opened reader)
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable {K B : Type} [Field K]

def inner (values : List K) (frequency : K) : K × K :=
  values.foldl (fun acc x => (acc.1 + x*acc.2,acc.2*frequency)) (0,1)

private theorem inner_eq (n : Nat) (v : Nat → K) (q : K) :
    inner ((List.range n).map v) q = (total n (fun j => v j*q^j), q^n) := by
  induction n with
  | zero => simp only [inner,List.range_zero,List.map_nil,List.foldl_nil,total,Semiring.pow_zero]
  | succ n ih =>
    unfold inner at *
    rw [List.range_succ,List.map_append,List.foldl_append,ih]
    simp only [List.map_singleton,List.foldl_cons,List.foldl_nil,total,Semiring.pow_succ]

theorem coefficient_eq (d : Domain K) (v : Nat → K) (k : Nat) :
    (inner ((List.range d.n).map v) ((d.generator⁻¹)^k)).1 * (d.n : K)⁻¹ =
      coefficient d v k := by
  rw [inner_eq,coefficient]
  exact CommSemiring.mul_comm _ _

/-- At a valid frequency the direct scan agrees with the normalized
radix-two inverse transform on exactly the same entries. -/
theorem inverse_eq (d : Domain K) (bits : Nat) (size : d.n = 2^bits)
    (v : Nat → K) (k : Nat) (hk : k < d.n) :
    (inner ((List.range d.n).map v) ((d.generator⁻¹)^k)).1 * (d.n : K)⁻¹ =
      RadixTransform.normalizedInverse bits d.generator v k := by
  rw [coefficient_eq,RadixTransform.inverse_eq_coefficient d bits size v k hk]

variable [DecidableEq K]

def scan (values : List K) (scale step : K) : Nat → K → Bool
  | 0, _ => true
  | n+1, frequency =>
    if (inner values frequency).1 * scale = 0 then
      scan values scale step n (frequency*step) else false

private theorem scan_iff (d : Domain K) (v : Nat → K) (j count : Nat) :
    scan ((List.range d.n).map v) (d.n : K)⁻¹ d.generator⁻¹ count ((d.generator⁻¹)^j) = true ↔
      ∀ k, j ≤ k → k < j+count → coefficient d v k = 0 := by
  induction count generalizing j with
  | zero =>
    rw [scan]
    exact ⟨fun _ _ _ _ => by omega,fun _ => rfl⟩
  | succ count ih =>
    rw [scan,coefficient_eq,← Semiring.pow_succ]
    split
    · next zero =>
      rw [ih]
      constructor
      · intro tail k low high
        by_cases hit : k = j
        · exact hit.symm ▸ zero
        · exact tail k (by omega) (by omega)
      · exact fun all k low high => all k (by omega) (by omega)
    · next nz =>
      exact ⟨fun h => Bool.noConfusion h, fun all => False.elim (nz (all j (by omega) (by omega)))⟩

variable [IsCharP K modulus]

/-- The fixed terminal length check implies the native size and degree
guards. The power of the original generator is the accumulated stride
of the five folds. All other lengths reject before the coefficient loop. -/
def check (values : List K) : Bool :=
  if values.length = 128 then
    let generator := (Geometry.initialRoot : K)^(16*16*8*8*4 : Nat)
    scan values (values.length : K)⁻¹ generator⁻¹ (values.length-2) ((generator⁻¹)^2)
  else false

theorem check_iff (v : Nat → K) :
    check (DeepPaths.vector v) = true ↔ accepts (Geometry.terminalDomain K) v := by
  have len : (DeepPaths.vector v).length = 128 := by
    rw [DeepPaths.vector,List.length_map,List.length_range]
  rw [check,if_pos len,Geometry.profile_coordinates.1,len]
  exact scan_iff (Geometry.terminalDomain K) v 2 126

/-- The accepted vector gives a line on the final coset reached from
the stride-16384 layer, with indices reduced modulo 128. -/
theorem affine (v : Nat → K) (ok : check (DeepPaths.vector v) = true) :
    ∃ a b : K, ∀ i, v (i%128) =
      a + b * (QueryPathsAlgebra.point DeepGeometry.s₄.stride i)^DeepGeometry.s₄.arity := by
  obtain ⟨a,b,eq⟩ := (Geometry.profile_terminal_iff v).mp ((check_iff v).mp ok)
  refine ⟨a,b,fun i => ?_⟩
  rw [DeepGeometry.push]
  change v (i%128) = a + b * QueryPathsAlgebra.point 65536 (i%128)
  rw [QueryPathsAlgebra.terminal_point]
  exact eq _ (Nat.mod_lt _ (by decide))

variable [Field B] {ctx : Nat} {d : Oracle.Table} {l : OracleStep.Link}
  (unique : (d.map Oracle.output).Nodup) (keys : Keys) (dec : Decoders B K)
  (chain : WalkRefinement.Chain K) {v : Fin 128 → K}
  (opened : Opened ctx d l keys.terminal dec.terminal v)
  (same : chain.terminal = List.ofFn v)

include unique opened same in
omit [DecidableEq K] [IsCharP K modulus] in
theorem terminal :
    chain.terminal = DeepPaths.vector ((reader keys dec).terminal (LeafReader.fixed ctx d l)) :=
  same.trans (DeepReader.terminal_vector unique keys dec opened).symm

include unique opened same in
theorem passed (ok : check chain.terminal = true) :
    accepts (Geometry.terminalDomain K) ((reader keys dec).terminal (LeafReader.fixed ctx d l)) := by
  rw [terminal unique keys dec chain opened same] at ok
  exact (check_iff _).mp ok

include unique opened same in
/-- The degree field of a verifier receipt needs only the result of the
computed Boolean check on the list displayed in the receipt. -/
theorem degree (computed : chain.degree = check chain.terminal) :
    chain.degree = true →
      accepts (Geometry.terminalDomain K) ((reader keys dec).terminal (LeafReader.fixed ctx d l)) :=
  fun ok => passed unique keys dec chain opened same (computed.symm.trans ok)

end Fastpq.Security.DeepTerminal

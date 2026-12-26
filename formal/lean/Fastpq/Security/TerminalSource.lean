import Fastpq.Security.DeepTerminal
import Fastpq.NumeratorDomain

/-! The q77 terminal callback after shape preflight. The walker folds its
domain once per authenticated layer. The generated loop starts at the
exclusive degree bound and stops at the first nonzero coefficient.
The projection interprets native arithmetic in the Goldilocks extension.
Run scripts/formal/fastpq_walk_refinement.py --check to compare its Rust
owners and both generated regions. -/

-- Rust: crates/fastpq_prover/src/backend.rs::fn from_lde_parameters(
-- Rust: crates/fastpq_prover/src/backend.rs::fn folded(self, arity:
-- Rust: crates/fastpq_prover/src/backend.rs::fn evaluations_have_degree_below(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROOT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const LDE_ROWS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const fn domain(&self)
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn preflight(

namespace Fastpq.Security.TerminalSource
open Lean.Grind WalkRefinement
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable {K : Type} [Field K] [DecidableEq K]

-- Begin translated terminal.
def generator (K : Type) [Field K] : K :=
  [16,16,8,8,4].foldl (fun g (arity : Nat) => g^arity)
    (((0x35c4528b4aa62eb8 : Nat) : K) ^ (2^(23-Nat.log2 8388608) : Nat))

def loop (xs : List K) (scale step : K) : Nat → K → Bool
  | 0, _ => true
  | count+1, freq =>
    let pair := xs.foldl (fun p v => (p.1 + v*p.2,p.2*freq)) ((0,1) : K × K)
    if pair.1 * scale ≠ 0 then false else loop xs scale step count (freq*step)

def run (xs : List K) : Bool :=
  if xs.length = 128 then
    let n := xs.length
    let bound := 2
    if n = 0 ∨ 2^n.log2 ≠ n ∨ bound = 0 ∨ bound > n then false else
      let step := (generator K)⁻¹
      loop xs (n:K)⁻¹ step (n-bound) (step^bound)
  else false
-- End translated terminal.

theorem folded (K : Type) [Field K] :
    generator K = (Geometry.initialRoot:K)^(16*16*8*8*4 : Nat) := by
  have stride : (2^(23-Nat.log2 8388608) : Nat) = 1 := by decide
  simp only [generator,stride,Semiring.pow_one,List.foldl_cons,List.foldl_nil,
    NumeratorDomain.powPow,Geometry.initialRoot]

theorem loop_eq (xs : List K) (scale step : K) (n : Nat) (freq : K) :
    loop xs scale step n freq = DeepTerminal.scan xs scale step n freq := by
  induction n generalizing freq with
  | zero => rfl
  | succ n ih =>
    rw [loop,DeepTerminal.scan]
    by_cases h : (DeepTerminal.inner xs freq).1 * scale = 0
    · simp only [DeepTerminal.inner] at h ⊢
      rw [if_neg (fun bad => bad h),if_pos h,ih]
    · simp only [DeepTerminal.inner] at h ⊢
      rw [if_pos h,if_neg h]

/-- The preflighted Rust loop supplies the degree field in the walk. -/
theorem check_eq (xs : List K) : run xs = DeepTerminal.check xs := by
  unfold run DeepTerminal.check
  split
  · next len =>
    have guards : ¬ (128 = (0:Nat) ∨ 2^Nat.log2 128 ≠ 128 ∨ (2:Nat) = 0 ∨ 2 > (128:Nat)) :=
      by decide
    simp only [len,if_neg guards,folded,loop_eq]
  · rfl

def chain (initial : Nat → K) (frames : List (QueryPaths.Frame K)) (xs : List K) : Chain K :=
  ⟨initial,frames,xs,run xs⟩

theorem degree (initial : Nat → K) (frames : List (QueryPaths.Frame K)) (xs : List K) :
    (chain initial frames xs).degree = DeepTerminal.check (chain initial frames xs).terminal :=
  check_eq xs

theorem affine [IsCharP K modulus] (v : Nat → K) :
    run (DeepPaths.vector v) = true ↔
      ∃ a b : K, ∀ j < 128,
        v j = a + b * ((Geometry.offset : K) * (Geometry.generator : K)^j) := by
  rw [check_eq,DeepTerminal.check_iff,Geometry.profile_terminal_iff]

end Fastpq.Security.TerminalSource

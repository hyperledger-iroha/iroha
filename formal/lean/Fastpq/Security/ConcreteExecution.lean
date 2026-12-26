import Fastpq.Security.Concrete
import Fastpq.Security.DeepIndexed
import Fastpq.Security.MaskLawSchedule
import Fastpq.Security.PurifiedVerifier

/-! The indexed and observable experiments for Appendix C on the concrete
field. The soundness statements take the unweighted curve result. The
raw simulation equality uses no coding, oracle or sampling hypotheses. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample(plan:
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_fri_layers<
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Concrete
open Std Lean.Grind FieldRealization FixedAirInputs
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
noncomputable section

variable (curve : Curve.Exact (evaluate (F := Extension)))

include curve in
/-- Initial rows, quotient and mask triples and every folded leaf are
specified by their exact verifier indices. -/
theorem indexed (d : PublicData Extension) (bad : ¬ Compiled.Satisfiable embedding d)
    (prover : List Nat → Option (DeepIndexed.Strategy Base Extension)) :
    Game.prob (DeepIndexed.experiment embedding d g prover) < 1/2^198 :=
  DeepIndexed.soundness embedding sizes d bad root (Agreement.correlated curve _) prover

open MaskLawSchedule in
/-- Equality of counts for every event on the visible tapes and algebraic
answers, including rejection. Sampling is uniform over complete raw tapes. -/
theorem simulation (d : PublicData Extension) (w : Witness embedding d)
    (event : Observation Extension → Bool) :
    let raw := SimulatorLaw.space (SimulatorLaw.streamSchedule HybridAbort.maskCount 6)
    raw.countP (fun x => event (run g (honest embedding sizes root d w) x)) =
      raw.countP (fun x => event (run g (simulator embedding d) x)) :=
  counts embedding sizes sizes_distinct root d w event

variable (policy : VerifierSchedule.Policy)

/-- The accepting branches of the typed schedule follow the verified
ten-tape program. The remaining callback semantics are in Execution. -/
theorem scheduled {t tree}
    (run : VerifierSchedule.Execution (profile curve) policy t [] tree) :
    Game.prob tree ≤ min 1 ((t:Rat)*Oracle.delta Game.costs.sum t) :=
  VerifierSchedule.classical run

theorem scheduled_example {tree}
    (run : VerifierSchedule.Execution (profile curve) policy (2^40) [] tree) :
    Game.prob tree < 1/2^157 :=
  classical_example curve (run.run (by simp [VerifierSchedule.Typed]))

open Purified
variable {R : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- The query alphabet, record normalization and projection are derived
from the circuit, a single Walsh normalization factor, and the q77 widths.
Callback semantics and the verifier work log are in Corresponds. -/
theorem circuit_example (attempts : Nat → Purified.Candidate Extension) (h : R) (norm : 2*h^2 = 1)
    (e : HybridExample.Embedding R) {logs : Nat → Log VerifierSchedule.alphabet}
    {bs : List (Outcome R logs)}
    (run : Circuit (q77 h norm) (2^40) (wires (q77 h norm) bs))
    (ok : ∀ z ∈ bs, Corresponds (profile curve) policy attempts z) :
    probability (q77 h norm) (event (profile curve) attempts logs) bs ≤ e.f (1/2^114) :=
  Purified.quantum_example (profile curve) policy attempts (q77 h norm) e run ok

end
end Fastpq.Security.Concrete

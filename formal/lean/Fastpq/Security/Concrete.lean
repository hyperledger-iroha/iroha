import Fastpq.Security.FieldRealization
import Fastpq.Security.MeasuredAgreement
import Fastpq.Security.DeepProtocol

/-! Appendix C.1–3 over the CPU field. An unweighted statement about
polynomial curves supplies the entire coding input. In the interactive
experiment we quantify over every prover strategy. In the oracle games
the records describe the transcript and its accepting continuations. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Concrete
open Std Lean.Grind FieldRealization FixedAirInputs Oracle OracleStep Hybrid Quantum CompressedRecord
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast
noncomputable section

variable (curve : Curve.Exact (evaluate (F := Extension)))

noncomputable def profile : Verifier.Profile Base Extension :=
  FieldRealization.profile (Agreement.correlated curve _)

include curve in
/-- Ten independent tapes, including the four dummy words. No bound on
the degree of any committed word is imposed as a premise. -/
theorem interactive (d : PublicData Extension) (bad : ¬ Compiled.Satisfiable embedding d)
    (prover : List Nat → Option (DeepProtocol.Strategy Base Extension)) :
    Game.prob (DeepProtocol.experiment embedding d g prover) < 1/2^198 :=
  DeepProtocol.soundness embedding sizes d bad root (Agreement.correlated curve _) prover

variable {o : Alphabet} {f : Interpreter o}

theorem classical {t tree} (run : Verifier.Classical (profile curve) f t [] tree) :
    Game.prob tree ≤ min 1 ((t:Rat)*delta Game.costs.sum t) :=
  Verifier.classical (profile curve) run

theorem classical_example {tree} (run : Verifier.Classical (profile curve) f (2^40) [] tree) :
    Game.prob tree < 1/2^157 :=
  Verifier.classical_example (profile curve) run

variable {R : Type} [CommRing R] [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem quantum (e : HybridExample.Embedding R) {t : Nat} {q b c : R}
    {rs : List (Record R Index)} (run : XorQuery.Reads R (parse f) t q)
    (part : XorQuery.Partition R q rs) (accepted : ∀ r ∈ rs, Verifier.Readout (profile curve) f r)
    (hb : 0 ≤ b) (hc : 0 ≤ c) (step : 2*e.f (delta Game.costs.sum t) ≤ b^2)
    (expand : 2*((5993:Nat):R)*e.f (1/2^256) ≤ c^2) :
    total rs Record.accept ≤ 1 ∧ total rs Record.accept ≤ (((2*t:Nat):R)*b + c)^2 :=
  Verifier.quantum (profile curve) e run part accepted hb hc step expand

theorem quantum_example (e : HybridExample.Embedding R) {q : R}
    {rs : List (Record R Index)} (run : XorQuery.Reads R (parse f) (2^40) q)
    (part : XorQuery.Partition R q rs) (accepted : ∀ r ∈ rs, Verifier.Readout (profile curve) f r) :
    total rs Record.accept ≤ e.f (1/2^114) :=
  Verifier.quantum_example (profile curve) e run part accepted

end
end Fastpq.Security.Concrete

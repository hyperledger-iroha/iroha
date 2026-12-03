import Fastpq.ColumnBounds
import Fastpq.SmtSlotDegree

/-! The public program's quadratic check and the source column extents
determine the masked numerator bound for every possible pad and challenge. -/

-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compile()
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn numerator_degree_bounds(&self, columns:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn new(
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::pub(super) fn new(trace_rows:

namespace Fastpq.ProfileDegree
open Lean.Grind Fastpq.GraphDegree Fastpq.FixedAirInputs Fastpq.FixedColumnGeometry
open Fastpq.OpeningView Fastpq.OpeningPrivacy Fastpq.AirEvaluator
open Fastpq.QuerySampler (modulus)
variable {K : Type} [Field K]

/-- Multiplication by the 923 constant alpha values and accumulation preserve
the largest coefficient width of the residues. -/
private theorem mixed {w : Nat} (fs : List (K → K)) (alphas : List K)
    (size : ∀ f ∈ fs, Represented w f) :
    Represented w (fun x => mix alphas (fs.map (fun f => f x))) := by
  have fold (fs : List (K → K)) (alphas : List K) (z : K → K) (hz : Represented w z)
      (bounded : ∀ f ∈ fs, Represented w f) :
      Represented w (fun x => ((fs.map (fun f => f x)).zip alphas).foldl
        (fun acc p => acc + p.1*p.2) (z x)) := by
    induction fs generalizing z alphas with
    | nil => exact hz
    | cons f fs ih =>
      cases alphas with
      | nil => exact hz
      | cons c alphas =>
        exact ih alphas _ (by simpa only [Nat.max_self] using
          PolynomialBounds.add hz (PolynomialBounds.scale (bounded f (.head _)) c))
          (fun g h => bounded g (.tail _ h))
  exact fold fs alphas _ (PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le w)) size

variable {B : Type} [Field B] [IsCharP B modulus] [DecidableEq K]

/-- All 923 slots on the full current/next openings contribute their own
transcript weight. The proof starts from the 301 unmasked trace extents. -/
theorem bounded (m : Map B K) (d : PublicData K) (trace : Columns B)
    (extent : ∀ j, (trace j).length = 65536) : AirNumerator.Bounded (d.air m) m trace := by
  intro r
  let hash (s : HashLedger.Slot) (x : K) := HashLedger.evaluateSlot d.ledger
    (fun j => ColumnBounds.hashInput m d trace r j x) (fun j => phase x j.val) s
  let smt (i : Fin 243) (x : K) := interpret (d.checker m x)
    (ColumnBounds.current m d trace r x) (ColumnBounds.next m d trace r x) (smtExpr d.statement i)
  let slots := ordered (fun i => hash (.inl i)) (fun i => hash (.inr i)) smt
  have hs (s) : Represented 196803 (hash s) :=
    QuadraticLedger.hash_slots d.ledger _ (ColumnBounds.hashInput_width m d trace r extent)
      (QuadraticLedger.checked_quadratic d.program d.quadratic) s
  have hm (i) : Represented 196803 (smt i) := PolynomialBounds.mono
    (SmtSlotDegree.slot_represented d.statement _ _ _ (ColumnBounds.current_width m d trace r extent)
      (ColumnBounds.next_width m d trace r extent) HashSlotDegree.q77_phase (ColumnBounds.sparse_width m d) i) (by decide)
  have member (f : K → K) (h : f ∈ slots) : Represented 196803 f := by
    simp only [slots, ordered, List.mem_append, List.mem_ofFn] at h
    rcases h with ((⟨i, rfl⟩ | ⟨i, rfl⟩) | ⟨i, rfl⟩)
    · exact hs (.inl i)
    · exact hs (.inr i)
    · exact hm i
  obtain ⟨p, width, atPoint⟩ := mixed slots (List.ofFn d.alphas) member
  refine ⟨p, width, fun x => (atPoint x).trans ?_⟩
  let atX (f : K → K) := f x
  have mapped := (ordered_map atX (fun i => hash (.inl i)) (fun i => hash (.inr i)) smt).symm
  apply congrArg (mix (List.ofFn d.alphas)) mapped |>.trans
  rfl

end Fastpq.ProfileDegree

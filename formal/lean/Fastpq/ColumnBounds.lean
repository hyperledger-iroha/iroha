import Fastpq.PolynomialBounds
import Fastpq.FixedAirData

/-! Exclusive widths of the reconstructed q77 row and the fixed selectors at
the actual current and rotated points used by the verifier. -/

-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn reconstruct(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn coefficient(&self, column:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_at<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn canonical_inputs<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn evaluate_fixed<F: PolynomialField>(

namespace Fastpq.ColumnBounds
open Lean.Grind Fastpq.GraphDegree Fastpq.FixedAirInputs Fastpq.FixedColumnGeometry
open Fastpq.OpeningView Fastpq.OpeningPrivacy
open Fastpq.QuerySampler (modulus)
variable {B K : Type} [Field B] [Field K]

theorem rotate {width : Nat} {f : K → K} (represented : Represented width f) (k : K) :
    Represented width (fun x => f (k*x)) := by
  obtain ⟨p, h, ev⟩ := represented
  exact ⟨NumeratorReplay.twist k 1 p, by rw [NumeratorReplay.length_twist]; exact h,
    fun x => by rw [NumeratorReplay.evalTwist, Semiring.one_mul, ev]⟩

theorem retained (m : Map B K) (trace : Columns B) (r : Pads B)
    (extent : ∀ j, (trace j).length = 65536) (j : Fin 301) :
    Represented 65698 (fun x => row m trace r x j) :=
  ⟨_, Nat.le_of_eq (MaskedCoefficients.maskedColumn_length m trace r j (extent j)),
    MaskedCoefficients.maskedColumn_at m trace r j (extent j)⟩

variable [IsCharP B modulus] [DecidableEq K]

def current (m : Map B K) (d : PublicData K) (trace : Columns B) (r : Pads B) (x : K) :=
  AirEvaluator.reconstruct (row m trace r x) ((d.checker m x).publicCurrent)

def next (m : Map B K) (d : PublicData K) (trace : Columns B) (r : Pads B) (x : K) :=
  AirEvaluator.reconstruct (row m trace r (m.apply (rotation : B)*x)) ((d.checker m x).publicNext)

omit [DecidableEq K] in
private theorem reconstruct {c : K → Fin 301 → K} {p : K → Fin 41 → K}
    (hc : ∀ i, Represented 65698 (fun x => c x i))
    (hp : ∀ i, Represented 65409 (fun x => p x i)) (i : Fin 342) :
    Represented 65698 (fun x => AirEvaluator.reconstruct (c x) (p x) i) := by
  unfold AirEvaluator.reconstruct PublicColumns.reconstruct
  cases h : PublicColumns.slot i with
  | inl j => exact PolynomialBounds.mono (hp j) (by decide)
  | inr j => exact hc j

theorem current_width (m : Map B K) (d : PublicData K) (trace : Columns B) (r : Pads B)
    (extent : ∀ j, (trace j).length = 65536) (i : Fin 342) :
    Represented 65698 (fun x => current m d trace r x i) :=
  reconstruct (retained m trace r extent) (PublicColumns.public_degree (root (F := K))) i

theorem next_width (m : Map B K) (d : PublicData K) (trace : Columns B) (r : Pads B)
    (extent : ∀ j, (trace j).length = 65536) (i : Fin 342) :
    Represented 65698 (fun x => next m d trace r x i) :=
  reconstruct (fun j => rotate (retained m trace r extent j) (m.apply (rotation : B)))
    (fun j => rotate (PublicColumns.public_degree (root (F := K)) j) (rotation : K)) i

def hashInput (m : Map B K) (d : PublicData K) (trace : Columns B) (r : Pads B) (i : Fin 620) (x : K) :=
  HashLedger.hashInputs (d.checker m x) (row m trace r x) (row m trace r (m.apply (rotation : B)*x)) i

theorem hashInput_width (m : Map B K) (d : PublicData K) (trace : Columns B) (r : Pads B)
    (extent : ∀ j, (trace j).length = 65536) (i : Fin 620) :
    Represented 65698 (hashInput m d trace r i) := by
  change Represented 65698 (fun x => hashInput m d trace r i x)
  by_cases h : i.val < 310
  · simpa only [hashInput, HashLedger.hashInputs, AirEvaluator.hashInput, dif_pos h, current] using
      current_width m d trace r extent ⟨i.val, by omega⟩
  · simpa only [hashInput, HashLedger.hashInputs, AirEvaluator.hashInput, dif_neg h, next] using
      next_width m d trace r extent ⟨i.val-310, by omega⟩

private theorem sparse_table (m : Map B K) (rs : List (SparsePublicTable.Row B)) (j : Fin 49)
    (roots : ∀ h ∈ rs.map SparsePublicTable.Row.point, h^65536 = 1)
    (unique : (rs.map SparsePublicTable.Row.point).Nodup) :
    Represented 65536 (fun x => SparsePublicTable.table 65536 (rs.map (SparsePublicTable.Row.map m)) x j) :=
  ⟨(SparsePublicTable.column 65536 j rs).map m.apply,
    by rw [List.length_map]; exact SparsePublicTable.extent ..,
    fun x => (SparsePublicTable.table_ext_polynomial m (by decide : 0 < 65536)
      (SparsePublicTable.traceDomain B).inverseExists rs x j roots unique).symm⟩

theorem sparse_width (m : Map B K) (d : PublicData K) (j : Fin 49) :
    Represented 65536 (fun x => (d.checker m x).sparse j) := by
  simp only [PublicData.checker, verifier]
  obtain ⟨_, roots, unique⟩ := SparsePublicTable.profile_geometry (d.fixedRows (B := B))
  exact sparse_table m _ j roots unique

end Fastpq.ColumnBounds

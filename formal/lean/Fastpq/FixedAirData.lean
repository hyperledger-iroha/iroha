import Fastpq.FixedColumnGeometry
import Fastpq.AirNumerator
import Fastpq.HashLedger
import Fastpq.QuadraticLedger
import Fastpq.SmtFixedRows

/-! Match the prover's periodic fixed-column cache and 49 public table
columns to the extension-field values used at the verifier's full point. -/

-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn prepare_polynomial_evaluator(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_into(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn build(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn evaluate_fixed<F: PolynomialField>(

namespace Fastpq.FixedAirInputs
open Lean.Grind Fastpq.OpeningPrivacy Fastpq.FixedColumnGeometry Fastpq.PublicColumns
open Fastpq.Algebra.Terminal (total)
open Fastpq.NumeratorDomain (point)
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable {B K : Type} [Field B] [Field K]

private theorem mapNat (m : Map B K) (n : Nat) : m.apply (n:B) = (n:K) := by
  induction n with
  | zero => simp only [Semiring.natCast_zero, m.zero]
  | succ n ih => simp only [Semiring.natCast_succ, m.add, ih, m.one]

private theorem mapNumeral (m : Map B K) (n : Nat) :
    m.apply (OfNat.ofNat n) = (OfNat.ofNat n : K) := by
  simpa only [Semiring.ofNat_eq_natCast] using mapNat m n

private theorem mapInverse (m : Map B K) (a : B) : m.apply a⁻¹ = (m.apply a)⁻¹ := by
  by_cases h : a = 0
  · simp only [h, Field.inv_zero, m.zero]
  · have hn : m.apply a ≠ 0 := fun e => h (m.injective (e.trans m.zero.symm))
    have prod := m.mul a a⁻¹
    rw [Field.mul_inv_cancel h, m.one] at prod
    have inv := Field.inv_mul_cancel hn
    calc
      _ = ((m.apply a)⁻¹ * m.apply a) * m.apply a⁻¹ := by rw [inv, Semiring.one_mul]
      _ = _ := by rw [Semiring.mul_assoc, ← prod, Semiring.mul_one]

private theorem mapTotal (m : Map B K) (n : Nat) (f : Nat → B) :
    m.apply (total n f) = total n (fun j => m.apply (f j)) := by
  induction n with
  | zero => exact m.zero
  | succ n ih => simp only [total, m.add, ih]

theorem cell_map (m : Map B K) (ps : Nat → B) (i : Fin 41) :
    m.apply (cell ps i) = cell (m.apply ∘ ps) i := by
  simp only [cell, Function.comp_apply]
  repeat' split
  all_goals simp_all only [m.mul, m.add, m.zero, mapTotal, mapNat, mapSub, mapNumeral m 24, mapNumeral m 48, mapNumeral m 72, mapNumeral m 83]
  all_goals rfl

private theorem rotation_map (m : Map B K) : m.apply (rotation : B) = rotation := by
  rw [rotation, mapPow, mapNat, rotation]

private theorem point_map (m : Map B K) (i : Nat) : m.apply (point i : B) = point i := by
  simp only [point, m.mul, mapPow, mapNat]

theorem phase_map (m : Map B K) (x : B) (j : Nat) : m.apply (phase x j) = phase (m.apply x) j := by
  simp only [phase, PeriodicSelectors.series, root, phaseGenerator, rotation, m.mul, mapInverse,
    mapPow, mapTotal, mapNat, mapNumeral m 512]

variable [IsCharP B modulus] [IsCharP K modulus]

/-- Public reconstruction at the verifier's point and its trace successor. -/
def verifier [DecidableEq K] (rs : List (SparsePublicTable.Row K)) (x : K) : AirEvaluator.Inputs K :=
  ⟨cell (phase x), cell (phase (rotation*x)), fun j => phase x j.val, SparsePublicTable.table 65536 rs x⟩

/-- The 4N evaluator looks up both public rows and the hash phases modulo 2048.
Its sparse matrix is indexed at the full coset coordinate. -/
def producer (sparse : Nat → Fin 49 → B) (i : Nat) : AirEvaluator.Inputs B :=
  ⟨cell (phase (point (i%2048))), cell (phase (point ((i+4)%2048))),
    fun j => phase (point (i%2048)) j.val, sparse i⟩

omit [IsCharP K modulus] in
theorem cache_agrees [DecidableEq K] (m : Map B K) (rs : List (SparsePublicTable.Row K))
    (sparse : Nat → Fin 49 → B) (i : Nat)
    (sparseAt : ∀ j, m.apply (sparse i j) = SparsePublicTable.table 65536 rs (point i) j) :
    (producer sparse i).map m.apply = verifier rs (point i) := by
  unfold producer verifier AirEvaluator.Inputs.map
  rw [cached_next]
  simp only [cached_phase]
  congr 1
  · funext k
    rw [Function.comp_apply, cell_map]
    exact congrArg (fun f => cell f k) (funext fun j => (phase_map m _ j).trans (by rw [point_map]))
  · funext k
    rw [Function.comp_apply, cell_map]
    exact congrArg (fun f => cell f k) (funext fun j =>
      (phase_map m _ j).trans (by rw [m.mul, rotation_map, point_map]))
  · funext j
    exact (phase_map m _ _).trans (by rw [point_map])
  · exact funext sparseAt

variable [DecidableEq B] [DecidableEq K]

/-- Both evaluations use the same compiled hash program, checked public SMT statement
and transcript coefficients. The fixed rows are generated from that statement. -/
structure PublicData (K : Type) where
  registers : Nat
  program : AirEvaluator.Program registers
  quadratic : QuadraticLedger.maxDegree program = 2
  equations : HashLedger.Equations registers
  smt : SmtFixedRows.Checked
  alphas : Fin 923 → K

def PublicData.statement (d : PublicData K) : AirEvaluator.Statement := d.smt.statement.roots

def PublicData.fixedRows (d : PublicData K) : Fin 704 → Fin 49 → B := SmtFixedRows.rows B d.smt

def PublicData.ledger (d : PublicData K) : AirEvaluator.Ledger := HashLedger.compile d.program d.equations

def PublicData.prover (d : PublicData K) : Nat → AirEvaluator.Inputs B :=
  producer fun i => SparsePublicTable.prepared (SparsePublicTable.profileRows (d.fixedRows (B := B))) (point i)

def PublicData.checker (m : Map B K) (d : PublicData K) : K → AirEvaluator.Inputs K :=
  verifier ((SparsePublicTable.profileRows (d.fixedRows (B := B))).map (SparsePublicTable.Row.map m))

omit [IsCharP K modulus] in
theorem source_agreement (m : Map B K) (d : PublicData K) (i : Nat) :
    (d.prover i).map m.apply = d.checker m (point i) := by
  obtain ⟨_, roots, unique⟩ := SparsePublicTable.profile_geometry (d.fixedRows (B := B))
  apply cache_agrees
  intro j
  rw [SparsePublicTable.prepared_eq_table _ _ _ roots unique, ← point_map m]
  exact (SparsePublicTable.table_map m (n := 65536) (by decide) (SparsePublicTable.traceDomain B).inverseExists
    _ _ _ roots unique).symm

def PublicData.air (m : Map B K) (d : PublicData K) : FixedView.Air K :=
  AirNumerator.compiledAir d.ledger d.statement d.alphas (d.checker m)

/-- All 923 equations at an original, unmasked execution row, before mixing
with verifier challenges. The successor of the last row is the first row. -/
def PublicData.baseResidues (d : PublicData K) (trace : OpeningView.Columns B)
    (i : Fin 65536) : List B :=
  let x := (rotation : B)^i.val
  let row (y : B) (j : Fin 301) := Sumeragi.Availability.Interpolation.evaluate (trace j) y
  AirEvaluator.residues d.ledger d.statement
    (verifier (SparsePublicTable.profileRows (d.fixedRows (B := B))) x) (row x) (row (rotation*x))

private theorem inputs_eq {s t : AirEvaluator.Inputs A}
    (hc : s.publicCurrent = t.publicCurrent) (hn : s.publicNext = t.publicNext)
    (hp : s.phases = t.phases) (hs : s.sparse = t.sparse) : s = t := by
  cases s
  cases t
  simp_all

omit [IsCharP K modulus] in
theorem verifier_map (m : Map B K) (d : PublicData K) (x : B) :
    (verifier (SparsePublicTable.profileRows (d.fixedRows (B := B))) x).map m.apply =
      d.checker m (m.apply x) := by
  obtain ⟨_, roots, unique⟩ := SparsePublicTable.profile_geometry (d.fixedRows (B := B))
  have phases (y : B) : m.apply ∘ phase y = phase (m.apply y) := funext (phase_map m y)
  apply inputs_eq <;> simp only [PublicData.checker, verifier, AirEvaluator.Inputs.map]
  · funext k
    rw [Function.comp_apply, cell_map, phases]
  · funext k
    rw [Function.comp_apply, cell_map, phases, m.mul, rotation_map]
  · funext j
    exact phase_map m x j.val
  · funext j
    exact (SparsePublicTable.table_map m (n := 65536) (by decide)
      (SparsePublicTable.traceDomain B).inverseExists _ _ j roots unique).symm

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
private theorem mix_zero (m : Map B K) (alphas : List K) (rs : List B)
    (valid : ∀ e ∈ rs, e = 0) : AirEvaluator.mixBase m alphas rs = 0 := by
  induction rs generalizing alphas with
  | nil => rfl
  | cons e rs ih =>
    cases alphas with
    | nil => rfl
    | cons a alphas =>
      have zero := valid e (by simp)
      simpa only [AirEvaluator.mixBase, List.zip_cons_cons, List.foldl_cons, zero, m.zero,
        Semiring.mul_zero, Semiring.add_zero] using ih alphas (fun u hu => valid u (by simp [hu]))

omit [IsCharP K modulus] in
/-- All base-row equations vanish before the verifier samples its challenges. -/
theorem valid_of_rows (m : Map B K) (d : PublicData K) (trace : OpeningView.Columns B)
    (valid : ∀ i, ∀ e ∈ d.baseResidues trace i, e = 0) :
    AirNumerator.Valid (d.air m) m trace := by
  intro i hi
  let x := (rotation : B)^i
  let row (y : B) (j : Fin 301) := Sumeragi.Availability.Interpolation.evaluate (trace j) y
  have here : m.apply x = (rotation : K)^i := (mapPow m _ _).trans (by rw [rotation_map])
  have next : m.apply (rotation*x) = (rotation : K)*rotation^i := by rw [m.mul, rotation_map, here]
  have embed (y : B) : m.apply ∘ row y = AirNumerator.unmaskedRow m trace (m.apply y) :=
    funext fun j => (OpeningPrivacy.mapEval m (trace j) y).symm
  have h := mix_zero m (List.ofFn d.alphas) _ (valid ⟨i,hi⟩)
  change AirEvaluator.mixBase m _ (AirEvaluator.residues _ _ _ (row x) (row (rotation*x))) = 0 at h
  rw [AirEvaluator.numerator_eq, verifier_map, embed, embed, here, next] at h
  exact h

end Fastpq.FixedAirInputs

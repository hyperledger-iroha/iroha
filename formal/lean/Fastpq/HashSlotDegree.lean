import Fastpq.HashLedger
import Fastpq.FixedColumnGeometry
import Fastpq.PolynomialBounds

/-! The compact hash AIR multiplies each compiled expression by its phase mask,
then takes a maximum of checked product widths over each slot's terms. This
module proves the bound for arbitrary emitted ledgers and specializes the
mask width to the concrete q77 phase polynomials. -/

-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::pub(super) fn numerator_degree_bounds(
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn numerator_degree_bounds(
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate_masks_with_scratch<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn mask_values<
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn evaluate<F: IntegerAirField>(&self, prefixes:
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn product(self, other:
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn from_inclusive(degree:

namespace Fastpq.HashSlotDegree
open Lean.Grind Fastpq.AirEvaluator Fastpq.GraphDegree
open Fastpq.HashLedger (Slot lookupTerms evaluateSlot)
variable {F : Type u} [Field F]

/-- The Rust wrapper duplicates only the widths for the rotated row. The 620
actual evaluator inputs are still distinct polynomials. -/
def rowWidths (columns : Fin 310 → Nat) (i : Fin 620) : Nat :=
  columns ⟨i.val % 310, by omega⟩

def sumBound (limit : Nat) (reg : Fin n → Nat) (mask : Nat) (acc : Nat) :
    List (Fin n × Fin m) → Option Nat
  | [] => some acc
  | t :: ts => do
    let term ← checkedProduct limit (reg t.1) mask
    sumBound limit reg mask (max acc term) ts

/-- The slot's try_fold starts at the exact zero polynomial. Every multiply is
checked before its bound enters the maximum, even when another term is larger. -/
def bound (limit : Nat) (l : Ledger) (reg : Fin l.count → Nat) (mask : Nat) (s : Slot) : Option Nat :=
  sumBound limit reg mask 0 (lookupTerms l s)

private theorem foldBound (width : Nat) (terms : List A) (f : A → F → F)
    (h : ∀ i, Represented width (f i)) (acc : F → F) (ha : Represented width acc) :
    Represented width (fun x => terms.foldl (fun a i => a + f i x) (acc x)) := by
  induction terms generalizing acc with
  | nil => exact ha
  | cons i ts ih =>
    exact ih (fun x => acc x + f i x) (by simpa using PolynomialBounds.add ha (h i))

private theorem zero (width : Nat) : Represented width (fun _ : F => 0) :=
  PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _)

/-- Prefix sums, subtraction of the two endpoints and accumulation across runs
preserve a common phase width, including empty and complete masks. -/
theorem mask_sound (phase : Fin 512 → F → F) (maskWidth : Nat)
    (hp : ∀ j, Represented maskWidth (phase j)) (runs : List Run) :
    Represented maskWidth (fun x => maskValue (fun j => phase j x) runs) := by
  have prefixes (i : Fin 513) : Represented maskWidth (fun x => phasePrefix (fun j => phase j x) i) :=
    foldBound maskWidth ((List.finRange 512).take i.val) phase hp _ (zero _)
  let run := fun (r : Run) (x : F) =>
    phasePrefix (fun j => phase j x) r.2 - phasePrefix (fun j => phase j x) r.1
  have hr (r : Run) : Represented maskWidth (run r) := by
    simpa only [Nat.max_self] using PolynomialBounds.sub (prefixes r.2) (prefixes r.1)
  exact foldBound maskWidth runs run hr _ (zero _)

private theorem sum_sound (limit : Nat) (reg : Fin n → Nat) (maskWidth : Nat)
    (value : Fin n → F → F) (mask : Fin m → F → F)
    (hv : ∀ j, Represented (reg j) (value j)) (hm : ∀ j, Represented maskWidth (mask j))
    (terms : List (Fin n × Fin m)) (acc : F → F) (accWidth : Nat)
    (ha : Represented accWidth acc) {out : Nat} (ok : sumBound limit reg maskWidth accWidth terms = some out) :
    Represented out (fun x => terms.foldl (fun a t => a + value t.1 x * mask t.2 x) (acc x)) := by
  induction terms generalizing acc accWidth with
  | nil =>
    simp only [sumBound, Option.some.injEq] at ok
    exact ok ▸ ha
  | cons t ts ih =>
    cases hc : checkedProduct limit (reg t.1) maskWidth with
    | none => simp [sumBound, hc] at ok
    | some k =>
      simp [sumBound, hc] at ok
      have ht : Represented k (fun x => value t.1 x * mask t.2 x) :=
        (checkedProduct_ok.mp hc).1 ▸ PolynomialBounds.mul (hv t.1) (hm t.2)
      exact ih _ (max accWidth k) (PolynomialBounds.add ha ht) ok

/-- Every successfully checked slot has a coefficient representative of its
computed width, even if the leading term cancels in the runtime sum. -/
theorem slot_sound (limit : Nat) (l : Ledger) (input : Fin 620 → F → F)
    (widths : Fin 620 → Nat) (phase : Fin 512 → F → F) (maskWidth : Nat)
    (hi : ∀ j, Represented (widths j) (input j)) (hp : ∀ j, Represented maskWidth (phase j))
    {reg : Fin l.count → Nat} (graph : evaluateDegrees limit widths l.program = some reg)
    (s : Slot) {out : Nat} (ok : bound limit l reg maskWidth s = some out) :
    Represented out (fun x => evaluateSlot l (fun j => input j x) (fun j => phase j x) s) := by
  let val := fun (j : Fin l.count) (x : F) => Program.execute (fun i => input i x) l.program j
  let masks := fun (i : Fin l.masks.length) (x : F) => maskValue (fun j => phase j x) l.masks[i]
  exact sum_sound limit reg maskWidth val masks (represented_graph limit input widths l.program hi graph)
    (fun i => mask_sound phase maskWidth hp l.masks[i]) (lookupTerms l s) _ 0 (zero _) ok

/-- A uniform bound on selected expression registers also gives a uniform
bound on each weighted slot, without assuming that the degree pass has run. -/
theorem slot_from_registers (l : Ledger) (input : Fin 620 → F → F) (phase : Fin 512 → F → F)
    (regWidth maskWidth : Nat)
    (values : ∀ j, Represented regWidth (fun x => Program.execute (fun i => input i x) l.program j))
    (phases : ∀ j, Represented maskWidth (phase j)) (s : Slot) :
    Represented (productWidth regWidth maskWidth)
      (fun x => evaluateSlot l (fun j => input j x) (fun j => phase j x) s) := by
  let term := fun (t : Fin l.count × Fin l.masks.length) (x : F) =>
    Program.execute (fun i => input i x) l.program t.1 * maskValue (fun j => phase j x) l.masks[t.2]
  have ht (t : Fin l.count × Fin l.masks.length) :
      Represented (productWidth regWidth maskWidth) (term t) :=
    PolynomialBounds.mul (values t.1) (mask_sound phase maskWidth phases _)
  exact foldBound _ (lookupTerms l s) term ht _ (zero _)

/-- q77's N−N/512+1 exclusive bound is 65409. The verifier's 512 phase
polynomials have precisely that many coefficient positions before mask addition. -/
theorem q77_phase {K : Type} [Field K] (i : Fin 512) :
    Represented 65409 (fun x : K => FixedColumnGeometry.phase x i.val) :=
  ⟨_, Nat.le_of_eq (PeriodicSelectors.coefficient_extent (FixedColumnGeometry.root i.val)),
    PeriodicSelectors.eval_coefficients _⟩

/-- All 597 local and 83 transition slots over the q77 selectors satisfy the
actual checked Rust bounds from the 310 declared column widths. -/
theorem q77_slots {K : Type} [Field K] (limit : Nat) (l : Ledger) (input : Fin 620 → K → K)
    (columns : Fin 310 → Nat) (hi : ∀ j, Represented (rowWidths columns j) (input j))
    {reg : Fin l.count → Nat} (graph : evaluateDegrees limit (rowWidths columns) l.program = some reg)
    (out : Slot → Nat) (accepted : ∀ s, bound limit l reg 65409 s = some (out s)) (s : Slot) :
    Represented (out s) (fun x => evaluateSlot l (fun j => input j x)
      (fun j => FixedColumnGeometry.phase x j.val) s) :=
  slot_sound limit l input (rowWidths columns) _ 65409 hi q77_phase graph s (accepted s)

end Fastpq.HashSlotDegree

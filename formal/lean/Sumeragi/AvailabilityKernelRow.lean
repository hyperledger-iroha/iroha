import Sumeragi.AvailabilityKernelLookup

/-! Arithmetic of one symbol column in the RS16 row kernel. Each term uses one
checked byte-table or nibble-table multiplication. Zero coefficients skip the
source and the accumulator starts at zero. -/
namespace Sumeragi.Availability.KernelRow

open Lean.Grind Interpolation

/-- The two scalar table formulas used by the row kernels. -/
inductive Tables where
  | bytes
  | nibbles
  deriving DecidableEq

private def lookup : Tables → UInt16 → UInt16 → Option UInt16
  | .bytes, c, w => (KernelLookup.buildBytes c).bind (fun tables => KernelLookup.byteMul tables w)
  | .nibbles, c, w => (KernelLookup.buildNibbles c).bind (fun tables => KernelLookup.nibbleMul tables w)

private theorem lookup_eq (tables : Tables) (c w : UInt16) :
    lookup tables c w = some (WordProduct.mul c w) := by
  cases tables with
  | bytes => exact KernelLookup.byteMul_correct c w
  | nibbles => exact KernelLookup.nibbleMul_correct c w

private def term (tables : Tables) (c : UInt16) (sample : Option UInt16) (acc : UInt16) : Option UInt16 :=
  if c = 0 then some acc
  else do
    let w ← sample
    let p ← lookup tables c w
    return acc ^^^ p

/-- Fold a column's terms into the given accumulator, in input order. -/
def accumulate {I : Type v} (tables : Tables) (indices : List I) (coefficient : I → UInt16)
    (sample : I → Option UInt16) (acc : UInt16) : Option UInt16 :=
  indices.foldlM (fun dst i => term tables (coefficient i) (sample i) dst) acc

/-- One nonzero term with a complete input symbol, through either native table. -/
theorem accumulate_cons_nonzero {I : Type v} (tables : Tables) (i : I) (rest : List I)
    (coefficient : I → UInt16) (sample : I → Option UInt16) (acc w : UInt16)
    (nonzero : coefficient i ≠ 0) (read : sample i = some w) :
    accumulate tables (i :: rest) coefficient sample acc =
      accumulate tables rest coefficient sample (acc ^^^ WordProduct.mul (coefficient i) w) := by
  simp [accumulate, List.foldlM_cons, term, nonzero, read, lookup_eq]

/-- A row fold reads coordinates only from its selected input list. -/
theorem accumulate_congr {I : Type v} (tables : Tables) (ix : List I) (c : I → UInt16)
    (left right : I → Option UInt16) (acc : UInt16) (agree : ∀ i ∈ ix, left i = right i) :
    accumulate tables ix c left acc = accumulate tables ix c right acc := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    simp only [accumulate, List.foldlM_cons, agree i (.head _)]
    cases term tables (c i) (right i) acc with
    | none => rfl
    | some next => exact ih next (fun j m => agree j (.tail _ m))

/-- The two kernel table layouts yield identical accumulators, including a
failed read at the same nonzero coefficient. -/
theorem accumulate_tables {I : Type v} (a b : Tables) (ix : List I) (c : I → UInt16)
    (src : I → Option UInt16) (acc : UInt16) :
    accumulate a ix c src acc = accumulate b ix c src acc := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    have eq : term a (c i) (src i) acc = term b (c i) (src i) acc := by
      cases seen : src i <;> simp [term, lookup_eq]
    simp only [accumulate, List.foldlM_cons, eq]
    cases term b (c i) (src i) acc with
    | none => rfl
    | some w => exact ih w

/-- Removing the zero coefficients preserves the complete fold, including failure
at a missing nonzero input. -/
theorem accumulate_filter {I : Type v} (tables : Tables) (ix : List I)
    (c : I → UInt16) (sample : I → Option UInt16) (acc : UInt16) :
    accumulate tables (ix.filter (fun i => c i != 0)) c sample acc =
      accumulate tables ix c sample acc := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    by_cases z : c i = 0
    · simpa [List.filter_cons, z, accumulate, List.foldlM_cons, term] using ih acc
    · simp only [List.filter_cons, bne_iff_ne.mpr z, if_true, accumulate, List.foldlM_cons]
      cases step : term tables (c i) (sample i) acc with
      | none => rfl
      | some w => exact ih w

/-- Adjacent groups can accumulate into a common destination in separate passes. -/
theorem accumulate_append {I : Type v} (tables : Tables) (left right : List I)
    (coefficient : I → UInt16) (sample : I → Option UInt16) (acc : UInt16) :
    accumulate tables (left ++ right) coefficient sample acc =
      (accumulate tables left coefficient sample acc).bind (accumulate tables right coefficient sample) := by
  unfold accumulate
  rw [List.foldlM_append]
  cases left.foldlM (fun dst i => term tables (coefficient i) (sample i) dst) acc <;> rfl

/-- Interpreting word products only requires interpreting one, XOR, and the
single polynomial reduction step used by the native basis. -/
structure Interpretation (F : Type u) [Field F] where
  embed : UInt16 → F
  x : F
  one : embed 1 = 1
  addition : ∀ a b, embed (a ^^^ b) = embed a + embed b
  generator : ∀ a, embed (Codec.mulX a) = x * embed a

variable {F : Type u} [Field F]

private theorem Interpretation.zero (r : Interpretation F) : r.embed 0 = 0 := by
  have add := r.addition 0 0
  rw [UInt16.xor_self] at add
  grind

private theorem accumulate_sum {I : Type v} (interp : Interpretation F) (tables : Tables)
    (indices : List I) (coefficient : I → UInt16) (sample : I → Option UInt16) (summand : I → F)
    (values : ∀ i ∈ indices, ∃ w, sample i = some w ∧ interp.embed (coefficient i) * interp.embed w = summand i)
    (acc : UInt16) :
    ∃ out, accumulate tables indices coefficient sample acc = some out ∧
      interp.embed out = interp.embed acc + indices.foldr (fun i rest => summand i + rest) 0 := by
  induction indices generalizing acc with
  | nil => exact ⟨acc, rfl, (AddCommMonoid.add_zero _).symm⟩
  | cons i rest ih =>
    obtain ⟨w, read, interpreted⟩ := values i (.head _)
    have step : ∃ next, term tables (coefficient i) (sample i) acc = some next ∧
        interp.embed next = interp.embed acc + summand i := by
      by_cases zero : coefficient i = 0
      · refine ⟨acc, by simp [term, zero], ?_⟩
        rw [← interpreted, zero, interp.zero, Semiring.zero_mul, AddCommMonoid.add_zero]
      · refine ⟨acc ^^^ WordProduct.mul (coefficient i) w, by simp [term, zero, read, lookup_eq], ?_⟩
        rw [interp.addition, WordProduct.embed_mul interp.embed interp.x interp.one interp.addition
          interp.generator, interpreted]
    obtain ⟨next, done, sum⟩ := step
    obtain ⟨out, ran, field⟩ := ih (fun j hj => values j (.tail _ hj)) next
    refine ⟨out, ?_, ?_⟩
    · simpa [accumulate, List.foldlM_cons, done] using ran
    · rw [field, sum, List.foldr_cons, AddCommMonoid.add_assoc]

/-- Both table formulas produce the native interpolation value from the supplied
coefficient words and samples. Every lookup needed by the column succeeds. -/
theorem nativeRow_correct {I : Type v} (interp : Interpretation F) (tables : Tables)
    (indices : List I) (point : I → F) (coefficient : I → UInt16) (read : I → Option UInt16)
    (weight sample : F → F) (target : F)
    (coefficients : ∀ i ∈ indices, interp.embed (coefficient i) =
      (factors (indices.map point) target * (target - point i)⁻¹) * weight (point i))
    (samples : ∀ i ∈ indices, ∃ w, read i = some w ∧ interp.embed w = sample (point i)) :
    ∃ out, accumulate tables indices coefficient read 0 = some out ∧
      interp.embed out = nativeRow (indices.map point) weight sample target := by
  rw [nativeRow_eq_foldr, List.foldr_map]
  apply (accumulate_sum interp tables indices coefficient read
    (fun i => sample (point i) * ((factors (indices.map point) target * (target-point i)⁻¹) * weight (point i))) ?_ 0).imp
  · intro out result
    simpa [interp.zero, AddCommMonoid.zero_add] using result
  · intro i member
    obtain ⟨w, found, eq⟩ := samples i member
    exact ⟨w, found, by rw [eq, coefficients i member, CommRing.mul_comm]⟩

/-- Checked little-endian source reads for one symbol position. -/
def readWord (row : Bytes) (col : Nat) : Option UInt16 := do
  let lo ← row[2*col]?
  let hi ← row[2*col+1]?
  return Codec.packLE lo hi

/-- At a source column containing two complete bytes in each selected row, the
checked kernel sum implements the symbol equation of the DA decoder. -/
theorem combine_correct [DecidableEq F] {g : Shape} (interp : Interpretation F)
    (r : Codec.Representation F g) (tables : Tables) (ix : List Nat) (row : Nat → Bytes)
    (col target : Nat) (coefficient : Nat → UInt16)
    (inside : ∀ j ∈ ix, j < g.width) (fits : ∀ j ∈ ix, 2*col+1 < (row j).length)
    (pack : ∀ lo hi, interp.embed (Codec.packLE lo hi) = r.pack lo hi)
    (coefficients : ∀ j ∈ ix, interp.embed (coefficient j) =
      (factors (ix.map r.point) (r.point target) * (r.point target - r.point j)⁻¹) *
      (factors ((ix.map r.point).erase (r.point j)) (r.point j))⁻¹) :
    ∃ out, accumulate tables ix coefficient (fun j => readWord (row j) col) 0 = some out ∧
      interp.embed out = Codec.combine r ix row col target := by
  apply nativeRow_correct interp tables ix r.point coefficient _ _ (Codec.sample r row col) _ coefficients
  intro j member
  have hi := fits j member
  have lo : 2*col < (row j).length := by omega
  refine ⟨Codec.packLE ((row j)[2*col]) ((row j)[2*col+1]), ?_, ?_⟩
  · simp [readWord, List.getElem?_eq_getElem hi, List.getElem?_eq_getElem lo]
  · rw [Codec.atPoint r row col j (inside j member), pack]
    simp [Codec.symbol, List.getElem?_eq_getElem hi, List.getElem?_eq_getElem lo]

end Sumeragi.Availability.KernelRow

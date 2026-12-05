import Sumeragi.AvailabilityFieldArithmetic
import Sumeragi.AvailabilityKernelRow

/-! The compact decoder's `interpolation_row` fold and three-way zip use the
checked native table operations. -/
namespace Sumeragi.Availability.FieldCoefficients

open Lean.Grind Interpolation
open FieldTableBuild (Tables Correct)

def numerator (t : Tables) (target : UInt16) (nodes : List UInt16) (acc : UInt16) :=
  nodes.foldlM (fun acc node => FieldArithmetic.mul t acc (target ^^^ node)) acc

private def write (t : Tables) (target top : UInt16) :
    List UInt16 → List UInt16 → List UInt16 → Option (List UInt16)
  | node :: nodes, w :: weights, _ :: dest => do
    let reciprocal ← (← FieldArithmetic.inv t (target ^^^ node))
    let first ← FieldArithmetic.mul t top reciprocal
    let coefficient ← FieldArithmetic.mul t first w
    return coefficient :: (← write t target top nodes weights dest)
  | _, _, dest => some dest

/-- The numerator visits every node. The writer stops at the first exhausted
slice, as in Rust's zipped iterator. -/
def compute (t : Tables) (target : UInt16) (nodes weights dest : List UInt16) := do
  let top ← numerator t target nodes 1
  write t target top nodes weights dest

variable {F : Type u} [Field F]

private theorem difference (r : KernelRow.Interpretation F) (a b : UInt16) :
    r.embed (a ^^^ b) = r.embed a - r.embed b := by
  have self := r.addition b b
  have zero := r.addition 0 0
  rw [UInt16.xor_self] at self zero
  rw [r.addition]
  grind

private theorem product (r : KernelRow.Interpretation F) (a b : UInt16) :
    r.embed (WordProduct.mul a b) = r.embed a * r.embed b :=
  WordProduct.embed_mul r.embed r.x r.one r.addition r.generator a b

private theorem numerator_correct {t : Tables} (ok : Correct t) (r : KernelRow.Interpretation F)
    (target : UInt16) (nodes : List UInt16) (acc : UInt16) :
    ∃ top, numerator t target nodes acc = some top ∧
      r.embed top = r.embed acc * factors (nodes.map r.embed) (r.embed target) := by
  induction nodes generalizing acc with
  | nil => exact ⟨acc, rfl, (Semiring.mul_one _).symm⟩
  | cons node nodes ih =>
    obtain ⟨top, filled, value⟩ := ih (WordProduct.mul acc (target ^^^ node))
    refine ⟨top, ?_, ?_⟩
    · simpa [numerator, FieldArithmetic.mul_correct ok] using filled
    · rw [value, product, difference, List.map_cons, factors, Semiring.mul_assoc]

private theorem write_correct {t : Tables} (ok : Correct t) (r : KernelRow.Interpretation F)
    (target top : UInt16) (nodes dest : List UInt16) (weight : UInt16 → UInt16)
    (size : dest.length = nodes.length) (absent : target ∉ nodes) :
    ∃ words, write t target top nodes (nodes.map weight) dest = some words ∧
      words.map r.embed = nodes.map (fun a =>
        (r.embed top * (r.embed target - r.embed a)⁻¹) * r.embed (weight a)) := by
  induction nodes generalizing dest with
  | nil =>
    have empty : dest = [] := List.length_eq_zero_iff.mp size
    subst dest; exact ⟨[], rfl, rfl⟩
  | cons a rest ih =>
    cases dest with
    | nil => simp at size
    | cons old dest =>
      have nz : target ^^^ a ≠ 0 := fun eq =>
        absent (List.mem_cons.mpr (.inl (UInt16.xor_eq_zero_iff.mp eq)))
      obtain ⟨v, invRead, unit⟩ := FieldArithmetic.inv_correct ok nz
      have invValue : r.embed v = (r.embed target - r.embed a)⁻¹ := by
        have equality := congrArg r.embed unit
        rw [product, difference, r.one, CommRing.mul_comm] at equality
        exact Field.eq_inv_of_mul_eq_one equality
      obtain ⟨restWords, wrote, meaning⟩ := ih dest (by simpa using size)
        (fun h => absent (.tail _ h))
      let first := WordProduct.mul top v
      refine ⟨WordProduct.mul first (weight a) :: restWords, ?_, ?_⟩
      · simp [write, invRead, FieldArithmetic.mul_correct ok, first, wrote]
      · simp [first, product, invValue, meaning]

/-- For an equally sized coefficient slice and one supplied weight word per
node, the table operations succeed at every missing target and compute all
Lagrange coefficients, in input order. -/
theorem compute_correct {t : Tables} (ok : Correct t) (r : KernelRow.Interpretation F)
    (target : UInt16) (nodes dest : List UInt16) (weight : UInt16 → UInt16)
    (size : dest.length = nodes.length) (absent : target ∉ nodes) :
    ∃ words, compute t target nodes (nodes.map weight) dest = some words ∧
      words.map r.embed = nodes.map (fun a =>
        (factors (nodes.map r.embed) (r.embed target) * (r.embed target-r.embed a)⁻¹) *
          r.embed (weight a)) := by
  obtain ⟨top, filled, topValue⟩ := numerator_correct ok r target nodes 1
  rw [r.one, Semiring.one_mul] at topValue
  obtain ⟨words, wrote, meaning⟩ := write_correct ok r target top nodes dest weight size absent
  exact ⟨words, by simp [compute, filled, wrote], by simpa only [topValue] using meaning⟩

end Sumeragi.Availability.FieldCoefficients

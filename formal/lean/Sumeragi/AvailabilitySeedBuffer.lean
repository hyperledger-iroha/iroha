import Sumeragi.AvailabilitySystematicWeights
import Sumeragi.AvailabilityWeightRules

/-! Initialization of the mutable slice in `rs16::systematic_weights`. Each
iteration reads its predecessor from the current buffer before overwriting the
next cell. The input slice may contain arbitrary scratch values. -/
namespace Sumeragi.Availability.SeedBuffer

open Lean.Grind Interpolation SystematicWeights
variable {F : Type u} [Field F] [DecidableEq F]

private def inverse? (x : F) : Option F := if x = 0 then none else some x⁻¹

private def write? (buffer : List F) (i : Nat) (value : F) : Option (List F) :=
  if i < buffer.length then some (buffer.set i value) else none

/-- Buffer after the writes to indices zero through the final argument, inclusive. -/
private def fill (g : F) (k : Nat) (initial : List F) : Nat → Option (List F)
  | 0 => do
    let first ← inverse? (seed g k)
    write? initial WeightRules.firstSlot first
  | i+1 => do
    let buffer ← fill g k initial i
    let divisor := g^(k-1-(i+1)) * (1 + g^(i+1))
    let reciprocal ← inverse? divisor
    let ratio := (1 + g^(k-(i+1))) * reciprocal
    let previous ← buffer[WeightRules.previous (i+1)]?
    write? buffer (WeightRules.systematicSlot (i+1)) (previous * ratio)

/-- Initialize a native weight slice, including its size validation. -/
def initializeWeights (g : F) (initial : List F) : Option (List F) :=
  let k := initial.length
  if k = 0 ∨ WeightRules.maxNodes < k then none else fill g k initial (k-1)

/-- The native size guard rejects the empty slice and slices exceeding the field order. -/
theorem invalidLength (g : F) (initial : List F)
    (invalid : initial.length = 0 ∨ 65535 < initial.length) : initializeWeights g initial = none := by
  unfold initializeWeights
  exact if_pos invalid

private theorem fill_prefix (g : F) (initial : List F) (expected : Nat → F)
    (valid : ∀ j < initial.length, weight g initial.length j = some (expected j))
    (i : Nat) (inside : i < initial.length) :
    ∃ out, fill g initial.length initial i = some out ∧ out.length = initial.length ∧
      (∀ j ≤ i, out[j]? = some (expected j)) ∧
      ∀ j, i < j → out[j]? = initial[j]? := by
  let k := initial.length
  induction i with
  | zero =>
    have first := valid 0 inside
    change inverse? (seed g initial.length) = some (expected 0) at first
    refine ⟨initial.set 0 (expected 0), ?_, List.length_set, ?_, ?_⟩
    · simp [fill, first, write?, WeightRules.firstSlot, inside]
    · intro j before
      have same : j = 0 := by omega
      subst j
      exact List.getElem?_set_self inside
    · intro j later
      exact List.getElem?_set_ne (by omega)
  | succ i ih =>
    obtain ⟨before, ran, size, correct, untouched⟩ := ih (by omega)
    let divisor := g^(k-1-(i+1)) * (1 + g^(i+1))
    have entry := valid (i+1) inside
    change (weight g k i >>= fun previous =>
      inverse? divisor >>= fun reciprocal =>
        some (previous * ((1+g^(k-(i+1))) * reciprocal))) = _ at entry
    rw [valid i (by omega)] at entry
    cases inverted : inverse? divisor with
    | none => simp [inverted] at entry
    | some reciprocal =>
      have next : expected i * ((1+g^(k-(i+1))) * reciprocal) = expected (i+1) := by
        simpa [inverted] using entry
      have within : i+1 < before.length := size.symm ▸ inside
      refine ⟨before.set (i+1) (expected (i+1)), ?_, List.length_set.trans size, ?_, ?_⟩
      · change (fill g k initial i >>= fun buffer =>
          inverse? divisor >>= fun r => buffer[i]? >>= fun v =>
            write? buffer (i+1) (v * ((1+g^(k-(i+1))) * r))) = _
        change fill g k initial i = some before at ran
        simp [ran, inverted, correct i (Nat.le_refl i), next, write?, within]
      · intro j earlier
        by_cases same : i+1 = j
        · subst j; exact List.getElem?_set_self within
        · rw [List.getElem?_set_ne same]
          exact correct j (by omega)
      · intro j later
        rw [List.getElem?_set_ne (by omega)]
        exact untouched j (by omega)

/-- Every existing cell is overwritten by its geometric inverse denominator.
The slice length is preserved and every checked read, write and inverse succeeds. -/
theorem initialized {g : F} (nonzero : g ≠ 0) (charTwo : (1 : F) + 1 = 0)
    (initial : List F) (positive : 0 < initial.length) (bounded : initial.length ≤ 65535)
    (unique : (nodes g initial.length).Nodup) :
    ∃ out, initializeWeights g initial = some out ∧ out.length = initial.length ∧
      ∀ i < initial.length, out[i]? = some (factors ((nodes g initial.length).erase (g^i)) (g^i))⁻¹ := by
  obtain ⟨out, ran, size, prefixCorrect, _⟩ := fill_prefix g initial _
    (fun _ inside => weight_correct nonzero charTwo unique inside) (initial.length-1) (by omega)
  refine ⟨out, ?_, size, fun i hi => prefixCorrect i (by omega)⟩
  have good : ¬(initial.length = 0 ∨ 65535 < initial.length) := by omega
  unfold initializeWeights
  exact (if_neg good).trans ran

end Sumeragi.Availability.SeedBuffer

import Sumeragi.CompiledPlanValidationProgram

/-! The loop iterates a shared borrow of the constructed vector. Each lookup
uses the same pre-install window. Rust's validator and full configuration
equality are the leaf contracts. -/
namespace Sumeragi.CompiledPlanValidation
open AppliedNotice

theorem accepts_eq {validateHeight : Config → UInt64 → Bool} {equal : Slot → Slot → Bool}
    (valid : Config → Bool) (validator : ∀ c, validateHeight c (2^64-1) = valid c)
    (slotsEqual : ∀ a b, equal a b = (a == b))
    (w : Window) (hh : UInt64) (x : UInt64 × Slot) :
    accepts validateHeight equal w hh x = admissible valid w hh x := by
  obtain ⟨k,v⟩ := x
  cases found : w k with
  | none => cases v <;> simp [accepts,admissible,found,validator]
  | some old =>
    cases old <;> cases v <;> simp [accepts,admissible,validator,slotsEqual,found]
    rename_i boundary predecessor c
    have different : (Slot.pending boundary predecessor == Slot.ready c) = false := by rfl
    by_cases atHeader : boundary = hh <;> simp [atHeader,different]

/-- The iterator stops on the first rejected candidate. Exhaustion returns
the entire original input with order and multiplicity preserved. -/
theorem scan_eq (accept : UInt64 × Slot → Bool) (original rest : List (UInt64 × Slot)) :
    scan accept original rest = if rest.all accept then some original else none := by
  induction rest with
  | nil => rfl
  | cons x xs ih =>
    rw [scan,List.all_cons]
    cases accept x <;> rw [ih] <;> cases xs.all accept <;> rfl

/-- Reaching a later candidate requires successful validation of the entire
earlier prefix. A rejected prefix makes the suffix irrelevant. -/
theorem scan_prefix (accept : UInt64 × Slot → Bool) (original pre rest : List (UInt64 × Slot)) :
    scan accept original (pre ++ rest) =
      if pre.all accept then scan accept original rest else none := by
  rw [scan_eq,scan_eq,List.all_append]
  cases pre.all accept <;> cases rest.all accept <;> rfl

theorem validate_eq {validateHeight : Config → UInt64 → Bool} {equal : Slot → Slot → Bool}
    (valid : Config → Bool) (validator : ∀ c, validateHeight c (2^64-1) = valid c)
    (slotsEqual : ∀ a b, equal a b = (a == b))
    (w : Window) (hh : UInt64) (xs : Option (List (UInt64 × Slot))) :
    validate validateHeight equal w hh xs = xs.filter (fun v => v.all (admissible valid w hh)) := by
  have check := funext (accepts_eq valid validator slotsEqual w hh)
  cases xs with
  | none => rfl
  | some ys => simp [validate,scan_eq,check,Option.filter]

def run (valid : Config → Bool) (w : Window) (hh : UInt64) (xs : Option (List (UInt64 × Slot))) :=
  validate (fun c _ => valid c) (· == ·) w hh xs

theorem run_eq (valid : Config → Bool) (w : Window) (hh : UInt64) (xs : Option (List (UInt64 × Slot))) :
    run valid w hh xs = xs.filter (fun v => v.all (admissible valid w hh)) :=
  validate_eq valid (fun _ => rfl) (fun _ _ => rfl) w hh xs

end Sumeragi.CompiledPlanValidation

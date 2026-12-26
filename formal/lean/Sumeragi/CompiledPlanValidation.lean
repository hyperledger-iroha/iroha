import Sumeragi.CompiledPlanValidationProgram

/-! The loop iterates a shared borrow of the constructed vector. Each lookup
uses the same pre-install window. Ready configurations use compiled height validation. Full
slot equality compares the complete projected configurations. -/
namespace Sumeragi.CompiledPlanValidation
open AppliedNotice

theorem accepts_eq {equal : Slot → Slot → Bool}
    (slotsEqual : ∀ a b, equal a b = (a == b))
    (w : Window) (hh : UInt64) (x : UInt64 × Slot) :
    accepts equal w hh x = admissible CompiledValidateHeight.valid w hh x := by
  obtain ⟨k,v⟩ := x
  cases found : w k with
  | none => cases v <;> simp [accepts,admissible,found,CompiledValidateHeight.valid]
  | some old =>
    cases old <;> cases v <;> simp [accepts,admissible,CompiledValidateHeight.valid,slotsEqual,found]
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

theorem validate_eq {equal : Slot → Slot → Bool}
    (slotsEqual : ∀ a b, equal a b = (a == b))
    (w : Window) (hh : UInt64) (xs : Option (List (UInt64 × Slot))) :
    validate equal w hh xs = xs.filter (fun v => v.all (admissible CompiledValidateHeight.valid w hh)) := by
  have check := funext (accepts_eq slotsEqual w hh)
  cases xs with
  | none => rfl
  | some ys => simp [validate,scan_eq,check,Option.filter]

def run (w : Window) (hh : UInt64) (xs : Option (List (UInt64 × Slot))) :=
  validate (· == ·) w hh xs

theorem run_eq (w : Window) (hh : UInt64) (xs : Option (List (UInt64 × Slot))) :
    run w hh xs = xs.filter (fun v => v.all (admissible CompiledValidateHeight.valid w hh)) :=
  validate_eq (fun _ _ => rfl) w hh xs

end Sumeragi.CompiledPlanValidation

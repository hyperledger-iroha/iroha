import Sumeragi.AppliedNotice

/-! Generated from the production applied_config_updates validation loop. -/
namespace Sumeragi.CompiledPlanValidation
open AppliedNotice

/-- validateHeight reports normal success of the Rust validator at the supplied
budget. equal compares the complete old and new ConfigSlot values. -/
def accepts (validateHeight : Config → UInt64 → Bool) (equal : Slot → Slot → Bool)
    (slots : Window) (headerHeight : UInt64) (update : UInt64 × Slot) : Bool :=
  let valid := match update.2 with | .ready c => validateHeight c (2^64-1) | .pending .. => true
  if valid then
    match slots update.1 with
    | none => true
    | some old =>
      match old, update.2 with
      | .pending atHeight _, .ready _ => if atHeight == headerHeight then true else equal old update.2
      | _, _ => equal old update.2
  else false

def scan (accept : UInt64 × Slot → Bool) (original : List (UInt64 × Slot)) :
    List (UInt64 × Slot) → Option (List (UInt64 × Slot))
  | [] => some original
  | x :: rest => if accept x then scan accept original rest else none

def validate (validateHeight : Config → UInt64 → Bool) (equal : Slot → Slot → Bool)
    (slots : Window) (headerHeight : UInt64) (candidates : Option (List (UInt64 × Slot))) :=
  candidates.bind fun xs => scan (accepts validateHeight equal slots headerHeight) xs xs

end Sumeragi.CompiledPlanValidation

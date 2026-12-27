import Sumeragi.AppliedNotice

/-! Generated from the production acknowledgement loop and retain closure. -/
namespace Sumeragi.CompiledWindow
open AppliedNotice

def insertAll (w : Window) : List (UInt64 × Slot) → Window
  | [] => w
  | (key, slot) :: tail =>
    insertAll (fun i => if i = key then some slot else w i) tail

/-- At the normal return of retain, before the anchoring check. The second
component is the original header passed to remember_header. -/
def run (s : State) (applied : UInt64) (header : Nat) (xs : List (UInt64 × Slot)) : State × Nat :=
  let changed := insertAll s.slots xs
  let floor := UInt64.ofNat (s.tip.height.toNat - 1)
  ({s with applied := applied, slots := fun i => if i ≥ floor then changed i else none}, header)

end Sumeragi.CompiledWindow

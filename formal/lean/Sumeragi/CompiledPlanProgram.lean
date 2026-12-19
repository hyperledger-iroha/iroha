import Sumeragi.AppliedNotice

/-! The production candidate vector at the validation iterator, including
the width-checked height operands, original slot values and array order. -/
namespace Sumeragi.CompiledPlan
open AppliedNotice

structure Helpers where
  contains : Epoch → UInt64 → Bool
  sameAuthority : Config → Config → Bool
  follows : Config → Config → Bool

def pendingAt (slots : Window) (nextHeight h : UInt64) (id : EpochId) : Bool :=
  match slots nextHeight with
  | some (.pending boundary predecessor) => boundary == h && predecessor == id
  | _ => false

def construct (ops : Helpers) (slots : Window) (current : Config) (h nextHeight later : UInt64) :
    Update → Option (List (UInt64 × Slot))
  | .continuation slot => do
    guard (h != current.epoch.last)
    let ok : Bool := match slot with
      | .ready next => ops.contains current.epoch later && ops.sameAuthority next current
      | .pending boundary predecessor =>
        ahead current.epoch.last 1 == some later && boundary == current.epoch.last &&
          predecessor == current.epoch.id
    guard ok
    return [(later, slot)]
  | .boundary next afterNext => do
    guard (h == current.epoch.last && ops.follows next current && ops.contains next.epoch nextHeight &&
      ops.sameAuthority afterNext next && ops.contains afterNext.epoch later &&
      pendingAt slots nextHeight h current.epoch.id)
    return [(nextHeight, .ready next), (later, .ready afterNext)]

def candidateWith (ops : Helpers) (slots : Window) (h : UInt64) (epoch : EpochId) (out : Update) := do
  let some (.ready current) := slots h | none
  guard (epoch == current.epoch.id && ops.contains current.epoch h)
  let nextHeight ← ahead h 1
  let later ← ahead h 2
  construct ops slots current h nextHeight later out

def epochHelpers : Helpers := ⟨Epoch.contains, Config.authority, Config.follows⟩

def candidate := candidateWith epochHelpers

end Sumeragi.CompiledPlan

import Sumeragi.HeightResume

/-! Generated from the normal return of BlockApplied's configuration retain
through the callback's normal exit. -/
namespace Sumeragi.CompiledResume
open AppliedNotice TipWindow

inductive Call where
  | wait | idle | maybeExecute | enter (target : UInt64) (late : Bool)
  deriving DecidableEq, Repr

def anchor (applied tip : UInt64) := sat applied 2 == sat tip 2

/-- These operands are read after the optional check_anchoring call. -/
def dispatch (applied tip round : UInt64) (awaiting : Bool) (slots : Window) : Call :=
  if awaiting then
    let target := sat tip 1
    match slots target with
    | some (.ready _) => .enter target true
    | _ => .wait
  else if sat applied 1 == round then .maybeExecute else .idle

end Sumeragi.CompiledResume

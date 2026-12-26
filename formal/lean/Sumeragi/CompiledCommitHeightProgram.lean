import Sumeragi.CommitInstall

/-! Generated from production rustc MIR by sumeragi_commit_height_ir.py. -/
namespace Sumeragi.CompiledCommitHeight

def trusted : CommitInstall.Via → Bool
  | .formed => true
  | .qc => false
  | .parentQC => false
  | .status => false
  | .sync => true

/-- Pair of direct cached-verifier invocation and original-QC installation. -/
def run (awaiting : Bool) (phase : VotePool.Kind) (qcHeight height : UInt64)
    (via : CommitInstall.Via) (verified : Bool) : Bool × Bool :=
  if awaiting then
    (false, false)
  else
    if (phase != .commit) then
      (false, false)
    else
      if (qcHeight != height) then
        (false, false)
      else
        if trusted via then
          (false, true)
        else
          if verified then
            (true, true)
          else
            (true, false)

end Sumeragi.CompiledCommitHeight

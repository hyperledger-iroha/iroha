-- Generated from the normal MIR of Core::install_commit.
import Sumeragi.CommitInstall

namespace Sumeragi.CompiledInstall
open CommitInstall
open VotePool (QC)

def execFlags (qc : QC) : Option Execution → Bool × Option UInt64
  | none => (false, none)
  | some (.pending request) => (false, (some request))
  | some (.valid result) => ((result == qc.fields.value.result), none)
  | some .invalid => (false, none)
  | some .retry => (false, none)

def runWith (drain : Store → List Entry → Result) (env : Env) (s : State) (qc : QC) : Installed :=
  let flags := execFlags qc (env.exec qc.fields.value.blockHash)
  let tip : Tip :=
    ⟨qc.fields.height, ⟨qc.fields.value.blockHash, qc.fields.value.result⟩,
      (some qc), flags.1, flags.2,
      (some ⟨s.tip.value.blockHash, s.tip.value.result⟩), s.tip.commitQC⟩
  let entry : Entry :=
    ⟨qc.fields.height, qc.fields.value.blockHash, qc, ⟨s.tip.value.blockHash, s.tip.value.result⟩⟩
  let want : Option Want :=
    if (s.blocks qc.fields.value.blockHash).isSome then none
    else some ⟨qc.fields.value.blockHash, qc.fields.height, (signerKeys env qc)⟩
  ⟨tip, want, drain s.blocks (s.pending ++ [entry])⟩

def run := runWith CommitInstall.flush

end Sumeragi.CompiledInstall

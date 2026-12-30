import Sumeragi.CompiledInstallProgram
import Sumeragi.CompiledCommitHeight

/-! Normal-return installation at the reducer's call boundary. The execution
map and body map use the Core's projected keys. Admission.result, equality,
cloning, collection operations, signer_keys, want and flush have their
specified projection semantics. The observations of want and flush are the
request arguments and the result of draining the pending FIFO. -/
namespace Sumeragi.CompiledInstall
open CommitInstall
open VotePool (QC)

theorem execFlags_eq (qc : QC) (e : Option Execution) :
    execFlags qc e = execution qc e := by
  cases e with
  | none => rfl
  | some e => cases e <;> rfl

/-- A normally returning flush implementation with the stated drain semantics
receives the original QC behind all older pending entries. -/
theorem runWith_eq_install (drain : Store → List Entry → Result)
    (h : ∀ store entries, drain store entries = flush store entries)
    (env : Env) (s : State) (qc : QC) : runWith drain env s qc = install env s qc := by
  simp only [runWith, install, Tip.fromQC, Entry.forQC, execFlags_eq, h]
  cases s.blocks qc.fields.value.blockHash <;> rfl

theorem run_eq_install (env : Env) (s : State) (qc : QC) :
    run env s qc = install env s qc := runWith_eq_install flush (fun _ _ => rfl) env s qc

/-- Joining the compiled commit guard to the compiled installation projection
preserves the model's rejection and installation results on all routes. -/
theorem commitHeight_eq (env : Env) (s : State) (awaiting : Bool) (current : UInt64)
    (via : Via) (verified : Bool) (qc : QC) :
    (if (CompiledCommitHeight.run awaiting qc.fields.kind qc.fields.height current via verified).2 then
       some (run env s qc) else none) = commitHeight env s awaiting current via verified qc := by
  simpa only [run_eq_install] using CompiledCommitHeight.install env s awaiting current via verified qc

end Sumeragi.CompiledInstall

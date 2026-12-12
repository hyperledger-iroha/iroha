import Sumeragi.CompiledCommitHeightProgram

/-! Relate the compiler's direct verifier and install call sites to certificate
installation. The input projection uses the named fields in rustc's aggregate
layouts. The verifier supplies its actual result; intervening calls and drops
must return normally. The Rust callee's state updates have a separate model. -/
namespace Sumeragi.CompiledCommitHeight

open CommitInstall

theorem route (via : Via) : trusted via = via.trusted := by cases via <;> rfl

/-- The cached verifier runs exactly once on eligible, externally supplied
certificates. Early rejection and already trusted routes skip the call. -/
theorem checked (awaiting : Bool) (kind : VotePool.Kind) (certHeight current : UInt64)
    (via : Via) (verified : Bool) :
    (run awaiting kind certHeight current via verified).1 =
      (!awaiting && kind == .commit && certHeight == current && !via.trusted) := by
  by_cases h : certHeight = current <;> cases awaiting <;> cases kind <;> cases via <;>
    cases verified <;> simp_all [run,trusted,Via.trusted]

/-- The result of the model is precisely the optional direct call on the
original QC, for all phases, including the two ends of the u64 height range. -/
theorem install (env : Env) (s : State) (awaiting : Bool) (current : UInt64)
    (via : Via) (verified : Bool) (qc : VotePool.QC) :
    (if (run awaiting qc.fields.kind qc.fields.height current via verified).2 then
        some (CommitInstall.install env s qc) else none) =
      commitHeight env s awaiting current via verified qc := by
  by_cases h : qc.fields.height = current <;> cases awaiting <;> cases k : qc.fields.kind <;>
    cases via <;> cases verified <;> simp_all [run,commitHeight,trusted,Via.trusted]

end Sumeragi.CompiledCommitHeight

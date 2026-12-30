import Sumeragi.CompiledCacheWritersProgram

/-! # The certificate cache writers, by caller

`CompiledCacheWritersProgram` is the MIR inventory of the reducer functions that change
`Core.cert_cache` and of every call of one. These facts place each writer among the operations
`CompiledCertCacheProgram.Op` models, which `CompiledIntakeCache.history_run` takes:

| Writer | Op | Reason it keeps `CacheHistory` (`CompiledIntakeCache`) |
| --- | --- | --- |
| `verify_qc_cached` | `qc` | `admits_qc`: verified at insertion |
| `verify_tc_cached` | `tc` | `admits_tc`: TC digest, and the high PrepareQC verified by `verify_tc` |
| `try_form_qc` → `cache_cert_qc` | `formedQc` | `admits_formedQc` (`Formation`), `admits_formedQc'` |
| `try_form_tc` | `formedTc` | `admits_formedTc`: TC digest |
| `restore_round` → `cache_cert_qc` | `restore` | `admits_restore`: verified by `record_matches_tip` |
| `enter_height` | `reset` | `CacheHistory.start` |
-/
namespace Sumeragi.CompiledCacheWriters
open CompiledCacheWritersProgram

/-- The unconditional insertion `cache_cert_qc` has two callers: `try_form_qc` (on the QC
`form_qc` returned, `Op.formedQc`) and `restore_round` (`Op.restore`). -/
theorem cacheCertQc_callers : ∀ e ∈ calls, e.2 = .cacheCertQc → e.1 = .tryFormQc ∨ e.1 = .restoreRound := by
  decide

/-- `restore_round` is called only from `enter_height`, after the cache reset (checked by the
translator on every normal path). -/
theorem restoreRound_callers : ∀ e ∈ calls, e.2 = .restoreRound → e.1 = .enterHeight := by
  decide

/-- Every writer but `cache_cert_qc` is one compiled cache operation or the reset. -/
theorem effect_op : ∀ e ∈ calls, e.2.effect = .insert → e.2 = .cacheCertQc := by
  decide

/-- Every writer is called. -/
theorem called (w : Writer) : ∃ e ∈ calls, e.2 = w := by
  cases w <;> decide

/-- No statement writes a whole `Core` through a reference. -/
theorem no_whole_core_write : wholeCoreWrites = [] := rfl

end Sumeragi.CompiledCacheWriters

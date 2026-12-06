import Sumeragi.CompiledResumeProgram

/-! The compiled late-entry call site and its ready configuration lookup. -/
namespace Sumeragi.CompiledResume
open AppliedNotice TipWindow

/-- The caller passes the same post-anchoring target to config and to
enter_height and requests late entry on every actual invocation. -/
theorem enter_iff (a t r target : UInt64) (awaiting late : Bool) (w : Window) :
    dispatch a t r awaiting w = .enter target late ↔
      awaiting = true ∧ target = sat t 1 ∧ late = true ∧
        ∃ c, w target = some (.ready c) := by
  cases awaiting with
  | false => simp [dispatch]; split <;> simp
  | true =>
    cases found : w (sat t 1) with
    | none => simp [dispatch,found]; rintro rfl rfl c h; simp_all
    | some slot =>
      cases slot with
      | pending b id => simp [dispatch,found]; rintro rfl rfl c h; simp_all
      | ready c => simp [dispatch,found]; grind

end Sumeragi.CompiledResume

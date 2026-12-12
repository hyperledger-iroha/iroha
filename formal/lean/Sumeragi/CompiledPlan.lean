import Sumeragi.CompiledPlanProgram

/-! The configuration map contains the ready or pending slot at its native
key. Epoch membership, authority equality and successor checks are supplied
by the corresponding Helpers fields. Normal projection excludes allocator
failure and unwinding. -/
namespace Sumeragi.CompiledPlan
open AppliedNotice

theorem pendingAt_eq (slots : Window) (nextHeight h : UInt64) (id : EpochId) :
    pendingAt slots nextHeight h id = (slots nextHeight == some (.pending h id)) := by
  cases old : slots nextHeight with
  | none => simp [pendingAt, old]
  | some slot =>
    cases slot with
    | ready c => simp [pendingAt, old]
    | pending b p =>
      apply Bool.eq_iff_iff.mpr
      simp [pendingAt, old]

theorem construct_eq (slots : Window) (current : Config) (h nextHeight later : UInt64) (out : Update) :
    construct epochHelpers slots current h nextHeight later out = planned current slots h nextHeight later out := by
  cases out with
  | continuation slot => cases slot <;> rfl
  | boundary next laterCfg => simp only [construct, epochHelpers, planned, pendingAt_eq]

/-- The candidate passed by reference to the native validation loop agrees
at every height, including checked-add exhaustion, and for either update
variant. The writer and candidate validator run after this boundary. -/
theorem candidate_eq (slots : Window) (h : UInt64) (epoch : EpochId) (out : Update) :
    candidate slots h epoch out = proposed slots h epoch out := by
  have steps : construct epochHelpers slots = fun c a b l u => planned c slots a b l u :=
    funext fun c => funext fun a => funext fun b => funext fun l => funext (construct_eq slots c a b l)
  unfold candidate candidateWith
  rw [steps]
  rfl

end Sumeragi.CompiledPlan

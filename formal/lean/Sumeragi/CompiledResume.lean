import Sumeragi.CompiledResumeProgram
import Sumeragi.CompiledWindow

/-! The optional anchoring helper can update local keys and the probe map.
Its checked MIR preserves every field read by the dispatch. An enter-height
call is observed at HeightResume.enter's round-entry boundary. A maybe-execute
call records the invocation. Neither observation implies eventual execution. -/
namespace Sumeragi.CompiledResume
open AppliedNotice TipWindow

def Call.interpret (onEnter : UInt64 → Bool → HeightResume.Action) : Call → HeightResume.Action
  | .wait => .wait
  | .idle => .idle
  | .maybeExecute => .maybeExecute
  | .enter h late => onEnter h late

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

def observe (s : State) (height : UInt64) (awaiting : Bool)
    (onEnter : UInt64 → Bool → HeightResume.Action) : HeightResume.Result :=
  ⟨anchor s.applied s.tip.height,
    (dispatch s.applied s.tip.height height awaiting s.slots).interpret onEnter⟩

/-- Only the late entry with a ready slot requires an enter_height contract.
Its outcome is the wait or initial-round observation before take_restore. -/
theorem observe_eq (s : State) (genesis height : UInt64) (awaiting : Bool)
    (onEnter : UInt64 → Bool → HeightResume.Action)
    (entry : ∀ t c, s.slots t = some (.ready c) →
      onEnter t true = HeightResume.enter s.applied genesis t (some (.ready c))) :
    observe s height awaiting onEnter = HeightResume.resume s genesis height awaiting := by
  cases awaiting with
  | false => simp [observe,anchor,dispatch,HeightResume.resume]; split <;> rfl
  | true =>
    cases found : s.slots (sat s.tip.height 1) with
    | none => simp [observe,anchor,dispatch,HeightResume.resume,HeightResume.enter,found,Call.interpret]
    | some slot =>
      cases slot with
      | pending b id => simp [observe,anchor,dispatch,HeightResume.resume,HeightResume.enter,found,Call.interpret]
      | ready c => simp [observe,anchor,dispatch,HeightResume.resume,found,Call.interpret,entry _ _ found]

def run (s : State) (genesis height : UInt64) (awaiting : Bool) :=
  observe s height awaiting (fun t _ => HeightResume.enter s.applied genesis t (s.slots t))

theorem run_eq (s : State) (genesis height : UInt64) (awaiting : Bool) :
    run s genesis height awaiting = HeightResume.resume s genesis height awaiting :=
  observe_eq _ _ _ _ _ (by intro t c found; rw [found])

def callback (hd : Headers) (valid : Config → Bool) (s : State) (e : AppliedNotice.Event)
    (genesis height : UInt64) (awaiting : Bool) :=
  (CompiledWindow.applyNotice s hd valid e).map fun p => run p.1 genesis height awaiting

theorem callback_eq (hd : Headers) (valid : Config → Bool) (s : State) (e : AppliedNotice.Event)
    (genesis height : UInt64) (awaiting : Bool) :
    callback hd valid s e genesis height awaiting = HeightResume.callback hd valid s e genesis height awaiting := by
  rw [callback,CompiledWindow.consume_eq,HeightResume.callback]
  cases consume hd valid s e <;> simp [run_eq]

end Sumeragi.CompiledResume

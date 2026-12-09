import Sumeragi.CompiledAppliedProgram
import Sumeragi.CompiledPlan
import Sumeragi.CompiledPlanValidation

/-! The first watermark store in the normally returning Rust acknowledgement
handler. The compiled configuration planner supplies its Option result, and
hashing uses the node's Crypto implementation. Rejection reaches DriverAnomaly.
CompiledWindow and CompiledResume cover the continuation after this write. -/
namespace Sumeragi.CompiledApplied
open AppliedNotice

theorem tipMatches_eq (s : State) (e : AppliedNotice.Event) :
    tipMatches s e = committed s.tip e := by
  by_cases tip : e.height = s.tip.height
  · simp [tipMatches, committed, tip]
  · by_cases prev : previousHeight s.tip.height = some e.height <;>
      simp [tipMatches, committed, tip, prev, eq_comm (a := some e.height)]

theorem watermark_eq {α} (s : State) (hd : Headers) (e : AppliedNotice.Event) (config : Option α) :
    watermark s hd e config =
      if authenticated s hd e then config.map (fun xs => (e.height, xs)) else none := by
  by_cases step : ahead s.applied 1 = some e.height <;>
    by_cases height : hd.height e.header = e.height <;>
    by_cases hash : hd.hash e.header = e.blockHash <;>
    cases commit : committed s.tip e <;> cases config <;>
    simp_all [watermark, authenticated, tipMatches_eq, eq_comm (a := some e.height)]

/-- A write observes exactly the applied height and write set accepted by the
application model, including rejection at the maximum u64 watermark. -/
theorem consume_eq (s : State) (hd : Headers) (e : AppliedNotice.Event) :
    watermark s hd e (updates CompiledValidateHeight.valid s.slots e.height (hd.height e.header) (hd.epoch e.header) e.config) =
      (consume hd CompiledValidateHeight.valid s e).map (fun xs => (e.height, xs)) := by
  rw [watermark_eq, consume]
  split <;> rfl

/-- Pass the ordered candidate vector from the planner to its validation loop. -/
def plan (hd : Headers) (s : State) (e : AppliedNotice.Event) :=
  CompiledPlanValidation.run s.slots (hd.height e.header)
    (CompiledPlan.candidate s.slots e.height (hd.epoch e.header) e.config)

theorem plan_eq (hd : Headers) (s : State) (e : AppliedNotice.Event) :
    plan hd s e =
      updates CompiledValidateHeight.valid s.slots e.height (hd.height e.header) (hd.epoch e.header) e.config := by
  rw [plan, CompiledPlanValidation.run_eq, CompiledPlan.candidate_eq, updates]

def firstWrite (hd : Headers) (s : State) (e : AppliedNotice.Event) :=
  watermark s hd e (plan hd s e)

theorem firstWrite_eq (hd : Headers) (s : State) (e : AppliedNotice.Event) :
    firstWrite hd s e = (consume hd CompiledValidateHeight.valid s e).map (fun xs => (e.height,xs)) := by
  rw [firstWrite, plan_eq, consume_eq]

theorem firstWrite_iff {hd s e height xs} :
    firstWrite hd s e = some (height, xs) ↔
      e.height = height ∧ e.height.toNat = s.applied.toNat + 1 ∧
      hd.height e.header = e.height ∧ hd.hash e.header = e.blockHash ∧
      committed s.tip e = true ∧
      updates CompiledValidateHeight.valid s.slots e.height (hd.height e.header) (hd.epoch e.header) e.config = some xs := by
  rw [firstWrite_eq]
  constructor
  · intro write
    cases eq : consume hd CompiledValidateHeight.valid s e with
    | none => simp [eq] at write
    | some ys =>
      simp only [eq, Option.map_some, Option.some.injEq, Prod.mk.injEq] at write
      obtain ⟨heightEq, rfl⟩ := write
      exact ⟨heightEq, accepted.mp eq⟩
  · rintro ⟨rfl, guards⟩
    rw [accepted.mpr guards]
    rfl

/-- A duplicate acknowledgement cannot write a second time, for any planner
result or later tip. Checked addition also rules out wrapping to height zero. -/
theorem stale (hd : Headers) (s : State) (e : AppliedNotice.Event)
    (old : e.height.toNat ≤ s.applied.toNat) : firstWrite hd s e = none := by
  cases eq : firstWrite hd s e with
  | none => rfl
  | some pair =>
    have consecutive := (firstWrite_iff.mp eq).2.1
    omega

end Sumeragi.CompiledApplied

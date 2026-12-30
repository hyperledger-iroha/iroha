import ParliamentUpgrade.ScheduleAdmissionRustSource

/-! Schedule admission structurally evaluates the committed timeline rather than treating
admission as a supplied result. Native transitions, their canonical identity/codec failures,
allocation and Ironwood support are parameterized at their exact operand boundaries. -/

-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn admit(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::pub(crate) fn enact(
-- Rust: crates/iroha_core/src/runtime/change_set/anonymous.rs::fn transition(

namespace ParliamentUpgrade.ScheduleAdmission
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Store)
open Enactment (Context Admission Verdict)

theorem member_timeline {h cs row} : row ∈ timeline h cs ↔ row ∈ h.records ∧
    row.2.status = .scheduled ∧ row.2.changeSet.effective < cs.effective := by
  simp [timeline, due, List.mem_mergeSort]

theorem ordered_timeline (h cs) : (timeline h cs).Pairwise (fun l r => order l r = true) := by
  apply List.pairwise_mergeSort
  · intro a b c; simp only [order, decide_eq_true_eq]; omega
  · intro a b; simp [order]; omega

inductive Chain (h : Host) : List Row → Store → Store → Prop
  | done (s : Store) : Chain h [] s s
  | next {entry rest prev final applied}
      (ran : h.checked entry.2.changeSet prev = .ok applied)
      (permitted : transition h entry.2.changeSet prev applied = .ok ())
      (remaining : Chain h rest (afterApply prev applied) final) : Chain h (entry :: rest) prev final

theorem step_ok {h prev cs next} : step h prev cs = .ok next ↔ ∃ applied,
    h.checked cs prev = .ok applied ∧ transition h cs prev applied = .ok () ∧
    next = afterApply prev applied := by
  cases run : h.checked cs prev with
  | error e => simp [step, run, bind, Except.bind]
  | ok a =>
    cases tr : transition h cs prev a with
    | error e => simp [step, run, tr, bind, Except.bind]
    | ok u => cases u; simp [step, run, tr, bind, Except.bind, pure, Except.pure, eq_comm]

theorem replay_refines {h rows prev final} : replay h prev rows = .ok final ↔ Chain h rows prev final := by
  constructor
  · intro ok
    induction rows generalizing prev with
    | nil => cases ok; exact .done _
    | cons entry rest ih =>
      cases ran : step h prev entry.2.changeSet with
      | error e => simp [replay, ran, bind, Except.bind] at ok
      | ok advanced =>
        obtain ⟨a, applied, permitted, rfl⟩ := step_ok.mp ran
        exact .next applied permitted (ih (by simpa [replay, ran, bind, Except.bind] using ok))
  · intro run
    induction run with
    | done => rfl
    | next applied permitted _ tail =>
      have stepResult := step_ok.mpr ⟨_, applied, permitted, rfl⟩
      simp [replay, stepResult, bind, Except.bind, tail]

/-- Admission establishes a successful path through *every* earlier scheduled change, followed
by this exact candidate. The target's Ironwood check sees its newly added descriptors as well. -/
structure Admitted (h : Host) (cs : ChangeSet) : Prop where
  identity : h.identify cs = .ok ()
  within : (timeline h cs).length * h.pairBytes ≤ h.pointerMax
  decode : h.reserveDecode ((timeline h cs).length * h.pairBytes) = .ok ()
  reserve : h.reserveVec (timeline h cs).length ((timeline h cs).length * h.pairBytes) = .ok ()
  completes : ∃ meets next, Chain h (timeline h cs) h.current meets ∧
    step h meets cs = .ok next ∧
    (h.ironwoodEnabled meets = true → h.ironwoodValid next.selection next.definitions = true)
  width : ∃ w, readWindow h cs = .ok w ∧ validWindow cs.effective w = true

/-- The width actually stored by enactment has a representable, nonempty
exclusive end. Spartan cutover is always an exact-height transition. -/
theorem Admitted.checked_window {h cs} (admitted : Admitted h cs) :
    validWindow cs.effective (projectedWindow h cs) = true ∧
      (cs.spartan = true → projectedWindow h cs = 1) := by
  obtain ⟨w, found, valid⟩ := admitted.width
  constructor
  · unfold projectedWindow
    rw [found]
    exact valid
  · intro cutover
    unfold projectedWindow readWindow
    rw [if_pos cutover]
    rfl

private theorem seq_ok {α β : Type} {v : Attempt α} {k : α → Attempt β} {out} :
    (v >>= k) = .ok out ↔ ∃ a, v = .ok a ∧ k a = .ok out := by cases v <;> simp [bind, Except.bind]

private theorem exists_unit (p : Unit → Prop) : (∃ a, p a) ↔ p () := by
  constructor
  · rintro ⟨⟨⟩, h⟩; exact h
  · exact fun h => ⟨(), h⟩

private theorem guard_ok (b : Bool) : guardOk b = .ok () ↔ b = false := by cases b <;> simp [guardOk]

theorem check_iff (h cs) : check h cs = .ok () ↔ Admitted h cs := by
  simp only [check, seq_ok, exists_unit, guard_ok, decide_eq_false_iff_not, Nat.not_lt,
    Bool.and_eq_false_iff, Bool.not_eq_false']
  constructor
  · rintro ⟨identity, size, decode, reserve, previous, path, next, ran, ironwood, width⟩
    refine ⟨identity, size, decode, reserve, ⟨previous, next, replay_refines.mp path, ran, ?_⟩, width⟩
    cases ironwood <;> simp_all
  · intro valid
    obtain ⟨previous, next, path, ran, ironwood⟩ := valid.completes
    refine ⟨valid.identity, valid.within, valid.decode, valid.reserve, previous, replay_refines.mpr path,
      next, ran, ?_, valid.width⟩
    cases en : h.ironwoodEnabled previous <;> simp [en, ironwood]


def admission : Attempt Unit → Admission
  | .ok () => .accept
  | .error .reject => .reject
  | .error (.localRefusal _) => .defer

def context (h : Host) (c : Context) : Context :=
  {c with admitSchedule := fun cs => admission (check h cs), supportWindow := projectedWindow h}

def observe (row : Option Record) : Attempt Scheduled → Option (Verdict × Option Record)
  | .ok result => some (.enacted, some result.record)
  | .error .reject => some (.failed, row)
  | .error (.localRefusal _) => none

theorem envelope_refines (c cs) : envelope c cs = G3Rust.rustEnvelope c cs 1 := rfl

/-- A successful loop writes under the same change-set ID, records the containment review and
emits the correct effective height. Millisecond notice and the original block notice remain
frozen in the new record. No predecessor selection or definition is installed at scheduling. -/
theorem success_exact {h scope c cs proposed notice result}
    (ok : schedule h scope c cs proposed notice = .ok result) :
    scope = .ok true ∧ envelope c cs = true ∧ Admitted h cs ∧ findRow h cs.id = none ∧
    result.id = cs.id ∧ result.record = Enactment.scheduled c.atPass cs proposed notice (projectedWindow h cs) ∧
    result.review = (cs.id, cs, c.atPass.height) ∧ result.event = (cs.id, cs.effective) := by
  cases scope with
  | error e => simp [schedule, bind, Except.bind] at ok
  | ok g =>
    cases g <;> cases env : envelope c cs <;> simp [schedule, env, guardOk, bind, Except.bind] at ok
    cases chk : check h cs with
    | error e => simp [chk] at ok
    | ok u =>
      cases u
      cases row : findRow h cs.id with
      | some old => simp [chk, row] at ok
      | none =>
        simp [chk, row, pure, Except.pure] at ok
        cases ok
        exact ⟨rfl, rfl, (check_iff ..).mp chk, rfl, rfl, rfl, rfl, rfl⟩

/-- G3's success, original child rollback on rejection, and deferral all agree with the
enactment effect using computed admission. A scope reader refusal is handled by G3's
earlier `globalReadable` gate; this theorem starts with a completed scope read. -/
theorem schedule_refines (h : Host) (c : Context) (cs proposed notice) :
    observe (findRow h cs.id) (schedule h (.ok c.global) c cs proposed notice) =
      Enactment.effect (context h c) (.schedule cs proposed notice) (findRow h cs.id) := by
  by_cases global : c.global = true <;> simp [schedule, context, Enactment.effect, global, guardOk, bind, Except.bind, observe]
  by_cases good : cs.network = c.network ∧ cs.root = .universal ∧
      Iroha.Isi.Runtime.satAdd c.atPass.height 1 ≤ cs.effective
  · obtain ⟨net, root, height⟩ := good
    have pass : envelope c cs = true := by simp [envelope_refines, G3Rust.rustEnvelope, net, root, Nat.not_lt_of_ge height]
    cases chk : check h cs with
    | error e => cases e <;> simp [net, root, height, pass, admission]
    | ok u => cases u; cases row : findRow h cs.id <;> simp [net, root, height, pass, admission, Enactment.scheduled, pure, Except.pure]
  · have fail : envelope c cs = false := Bool.eq_false_iff.mpr (fun yes => good (by simpa [envelope, Nat.not_lt, and_assoc] using yes))
    simp [fail, good]

/-- Every original local refusal produced during admission is propagated without entering the
existing-row, containment-review or event paths. The G3 projection later maps this to deferral. -/
theorem local_refusal_preserved {h c cs proposed notice reason}
    (passed : envelope c cs = true) (refused : check h cs = .error (.localRefusal reason)) :
    schedule h (.ok true) c cs proposed notice = .error (.localRefusal reason) := by
  simp [schedule, passed, refused, guardOk, bind, Except.bind]

/-- The G3 source program instantiated with this actual timeline agrees with the concrete
schedule projection, including a refusal to read the routing root before the envelope. -/
theorem native_schedule_refines (h : Host) (g : G3Rust.Host) (c : Context)
    (cs proposed notice) (unavailable : Nat) :
    G3Rust.nativeVerdict (findRow h cs.id)
      (G3Rust.rustNative g (context h c) (.schedule cs proposed notice) (findRow h cs.id)) =
    observe (findRow h cs.id) (schedule h
      (if g.globalReadable then .ok c.global else .error (.localRefusal unavailable)) c cs proposed notice) := by
  cases hg : g.globalReadable with
  | false => simp [G3Rust.rustNative, G3Rust.nativeVerdict, hg, schedule, observe, bind, Except.bind]
  | true => simpa [hg] using (G3Rust.native_refines hg (context h c) (.schedule cs proposed notice)
      (findRow h cs.id)).trans (schedule_refines h c cs proposed notice).symm

end ParliamentUpgrade.ScheduleAdmission

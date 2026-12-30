import Iroha.Isi.Privacy.ManagedApply

namespace Iroha.Isi.Privacy.Managed.Submit

theorem pay_frame (h : (pay c a e v).run w = .ok ((),mid)) :
    mid.fam.spent = w.fam.spent ∧ mid.fam.pool = w.fam.pool ∧ mid.fam.common = w.fam.common := by
  unfold pay at h
  split at h
  · simp at h; subst mid; exact ⟨rfl,rfl,rfl⟩
  · rw [Prog.run_lift] at h
    split at h <;> simp_all [bridgeLens]
    subst mid
    exact ⟨rfl,rfl,rfl⟩

theorem spent_before (h : (run role c a e).run w = .ok ((),w')) {n} (mem : n ∈ e.statement.inputs) :
    w.fam.spent e.statement.group n = none := by
  obtain ⟨_,_,v,_,hg,_⟩ := (ok_iff ..).mp h
  obtain ⟨i, hi⟩ := List.mem_iff_getElem?.mp mem
  have member := List.mk_mem_zipIdx_iff_getElem?.mpr hi
  apply Option.isNone_iff_eq_none.mp
  apply hg ((w.fam.spent e.statement.group n).isNone,.alreadyExists)
  apply List.mem_append_left
  apply List.mem_append_right
  apply List.mem_append_left
  apply List.mem_flatMap.mpr
  exact ⟨(n,i),member,by simp⟩

theorem no_double_spend (fst : (run role c a e).run w = .ok ((),mid))
    (snd : (run role' c' a' e').run mid = .ok ((),last)) (same : e.statement.group = e'.statement.group)
    {n} (used : n ∈ e.statement.inputs) : n ∉ e'.statement.inputs := by
  intro again
  have existsRow := spent_after fst used
  rw [same,spent_before snd again] at existsRow
  cases existsRow

theorem retained_spent (h : (run role c a e).run w = .ok ((),w')) (g : RootGroup) (n : Nat)
    (old : (w.fam.spent g n).isSome) : (w'.fam.spent g n).isSome := by
  obtain ⟨_,_,v,_,_,f,_,mid,hm,rfl⟩ := (ok_iff ..).mp h
  have hf := (pay_frame hm).1
  by_cases same : g = e.statement.group
  · subst g
    by_cases used : n ∈ e.statement.inputs <;> simp_all [save,putRow]
  · simp [save,putRow,same,hf,old]

inductive Reachable (initial : World State) : World State → Prop
  | start : Reachable initial initial
  | submit : Reachable initial w → (run role c a e).run w = .ok ((),w') → Reachable initial w'

theorem reachable_spent (h : Reachable initial w) (g n) (old : (initial.fam.spent g n).isSome) :
    (w.fam.spent g n).isSome := by
  induction h with
  | start => exact old
  | submit _ hs ih => exact retained_spent hs g n ih

theorem current_head_advances (h : (run role c a e).run w = .ok ((),w')) :
    ∃ v, Snapshot.load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount = some v ∧
    (w'.fam.pool.heads e.statement.group).map (·.latest.epoch) = some (v.head.latest.epoch+1) := by
  obtain ⟨_,_,v,hv,_,f,_,mid,_,rfl⟩ := (ok_iff ..).mp h
  exact ⟨v,hv,by simp [save,putRow]⟩

end Iroha.Isi.Privacy.Managed.Submit

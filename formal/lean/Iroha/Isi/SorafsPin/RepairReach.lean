import Iroha.Isi.SorafsPin.RepairFacts

/-!
# The repair ledger over every reachable state
-/

namespace Iroha.Isi.SorafsPin.Repair

theorem length_put_new (t : Table Nat Task) (j : Nat) (v : Task) (h : t.get j = none) :
    (t.put j v).length = t.length + 1 := by
  induction t with
  | nil => simp [Table.put]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · simp [Table.get, hx] at h
    · simp only [Table.get, hx, if_false] at h
      simp [Table.put, hx, ih h]

theorem length_put_old (t : Table Nat Task) (j : Nat) (u v : Task) (h : t.get j = some u) :
    (t.put j v).length = t.length := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · simp [Table.put, hx]
    · simp only [Table.get, hx, if_false] at h
      simp [Table.put, hx, ih h]

/-- The ledger status counts exactly the stored tasks. -/
structure Counts (st : Status) (ts : Table Nat Task) : Prop where
  tasks : st.tasks = ts.length
  leased : st.leased = ts.sum leaseW
  terminal : st.terminal = ts.sum termW
  completed : st.completed = ts.sum complW
  failed : st.failed = ts.sum failW
  escalated : st.escalated = ts.sum escW
  slashes : st.slashes = ts.sum slashW
  appeals : st.appeals = ts.sum appealW

structure Ok (s : State) : Prop where
  tasks : ∀ id t, s.tasks.get id = some t → TaskOk t ∧ t.report.ticket = id
  counts : ∀ st, s.status = some st → Counts st s.tasks
  empty : s.status = none → s.tasks = []

theorem counts_put {st st' : Status} {ts : Table Nat Task} {id : Nat} {t t' : Task}
    (hg : ts.get id = some t) (c : Counts st ts) (d : Counted t st t' st') :
    Counts st' (ts.put id t') := by
  have h1 := Table.sum_put_old leaseW ts id t t' hg
  have h2 := Table.sum_put_old termW ts id t t' hg
  have h3 := Table.sum_put_old complW ts id t t' hg
  have h4 := Table.sum_put_old failW ts id t t' hg
  have h5 := Table.sum_put_old escW ts id t t' hg
  have h6 := Table.sum_put_old slashW ts id t t' hg
  have h7 := Table.sum_put_old appealW ts id t t' hg
  obtain ⟨c0, c1, c2, c3, c4, c5, c6, c7⟩ := c
  obtain ⟨d0, d1, d2, d3, d4, d5, d6, d7⟩ := d
  refine ⟨by rw [length_put_old _ _ _ _ hg]; omega, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;> omega

theorem slash_none {t : Task} (ok : TaskOk t) (h : t.terminal = none) : t.slash = none := by
  cases hs : t.slash with
  | none => rfl
  | some s =>
    obtain ⟨k, hk, _⟩ := ok.slash.1 (by simp [hs])
    rw [h] at hk; cases hk

theorem Submit.preserves {env a source r} {w w' : World State}
    (h : (Submit.exec env a source r).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨cm, ⟨_, rfl⟩ | ⟨st, f, rfl⟩⟩ := (Submit.exec_ok_iff ..).1 h
  · exact ok
  refine ⟨fun id t ht => ?_, fun st' hst => ?_, fun hn => by simp [submitted] at hn⟩
  · simp only [submitted, Table.get_put] at ht
    split at ht
    · rename_i hid
      cases ht
      exact ⟨⟨rfl, by simp [newTask], by simp [newTask], by simp [newTask], by simp [newTask]⟩, hid⟩
    · exact ok.tasks id t ht
  · simp only [submitted, Option.some.injEq] at hst
    subst hst
    have hs := f.status
    unfold submitStatus at hs
    dsimp only at hs
    split at hs
    · cases hs
    simp only [Option.map_eq_some_iff] at hs
    obtain ⟨n, hn, rfl⟩ := hs
    have hn := inc_some hn
    have hc : Counts (w.fam.status.getD {}) w.fam.tasks := by
      cases hw : w.fam.status with
      | some x => exact ok.counts x hw
      | none => have := ok.empty hw; rw [this]; constructor <;> rfl
    obtain ⟨c0, c1, c2, c3, c4, c5, c6, c7⟩ := hc
    have ht := f.ticket
    show Counts _ (w.fam.tasks.put r.ticket (newTask w.fam a source r))
    refine ⟨by rw [length_put_new _ _ _ ht, hn, c0], ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;>
      rw [Table.sum_put_new _ _ _ _ ht] <;>
      simp [newTask, leaseW, termW, complW, failW, escW, slashW, appealW] <;> assumption

theorem Act.preserves {env x a q} {w w' : World State}
    (h : (Act.exec env x a q).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨_, _, t, ht, ⟨_, rfl⟩ | ⟨_, y, hy, rfl⟩⟩ := (Act.exec_ok_iff ..).1 h
  · exact ok
  obtain ⟨tk, hid⟩ := ok.tasks _ _ ht
  obtain ⟨st, f⟩ := act_facts hy (slash_none tk)
  refine ⟨fun id u hu => ?_, fun st' hst => ?_, fun hn => by simp [acted] at hn⟩
  · simp only [acted, Table.get_put] at hu
    split at hu
    · rename_i hq
      cases hu
      refine ⟨⟨?_, ?_, f.outcome.exclusive, f.outcome.slash, ?_⟩, ?_⟩
      · rw [f.nextRev, f.receipts, tk.rev]; simp
      · rw [f.receipts]; have := f.room; simp; omega
      · rw [f.outcome.appeal]
        intro ha
        have h1 := tk.appeal ha
        obtain ⟨k, hk, _⟩ := tk.slash.1 h1
        rw [f.live] at hk; cases hk
      · rw [f.outcome.report, hid, hq]
    · exact ok.tasks id u hu
  · simp only [acted, Option.some.injEq] at hst
    subst hst
    exact counts_put ht (ok.counts st f.status) f.counted

theorem Appeal.preserves {env a q ev rs} {w w' : World State}
    (h : (Appeal.exec env a q ev rs).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨_, _, t, ht, ⟨_, rfl⟩ | ⟨_, y, hy, rfl⟩⟩ := (Appeal.exec_ok_iff ..).1 h
  · exact ok
  obtain ⟨tk, hid⟩ := ok.tasks _ _ ht
  obtain ⟨st, sl, hst, hsl, _, _, _, h1, h2, h3, h4, h5, h6, _, h8, _, hc⟩ := appeal_facts hy
  refine ⟨fun id u hu => ?_, fun st' hs => ?_, fun hn => by simp [acted] at hn⟩
  · simp only [acted, Table.get_put] at hu
    split at hu
    · rename_i hq
      cases hu
      refine ⟨⟨?_, ?_, ?_, ?_, fun _ => by rw [h5, hsl]; rfl⟩, by rw [h8, hid, hq]⟩
      · rw [h1, h2, tk.rev]; simp
      · rw [h2]; simp; omega
      · rw [h4, h6]; exact tk.exclusive
      · rw [h4, h5]; exact tk.slash
    · exact ok.tasks id u hu
  · simp only [acted, Option.some.injEq] at hs
    subst hs
    exact counts_put ht (ok.counts st hst) hc

inductive Step (env : Env) : World State → World State → Prop
  | submit {a s r w w'} (h : (Submit.exec env a s r).run w = .ok ((), w')) : Step env w w'
  | act {x a q w w'} (h : (Act.exec env x a q).run w = .ok ((), w')) : Step env w w'
  | appeal {a q e r w w'} (h : (Appeal.exec env a q e r).run w = .ok ((), w')) : Step env w w'
  /-- The next block, or any write outside the repair ledger. -/
  | other {w w' : World State} (h1 : w'.fam.tasks = w.fam.tasks) (h2 : w'.fam.status = w.fam.status)
      (h3 : w.fam.nowMs ≤ w'.fam.nowMs) : Step env w w'

theorem Step.preserves {env} {w w' : World State} (h : Step env w w') (ok : Ok w.fam) : Ok w'.fam := by
  cases h with
  | submit h => exact Submit.preserves h ok
  | act h => exact Act.preserves h ok
  | appeal h => exact Appeal.preserves h ok
  | other h1 h2 _ => exact ⟨h1 ▸ ok.tasks, by rw [h1, h2]; exact ok.counts, by rw [h1, h2]; exact ok.empty⟩

inductive Reachable (env : Env) (init : World State) : World State → Prop
  | refl : Reachable env init init
  | step {w w'} : Reachable env init w → Step env w w' → Reachable env init w'

/-- Exclusive leases, single terminal outcomes, single appeals, exact revisions, the receipt bound and
exact counters hold in every reachable state. -/
theorem Reachable.ok {env} {init w : World State} (hi : Ok init.fam) (h : Reachable env init w) :
    Ok w.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- A terminal outcome and a slash never change; a task is never removed. -/
theorem Step.final {env} {w w' : World State} (h : Step env w w') (ok : Ok w.fam) {id : Nat} {t : Task}
    (ht : w.fam.tasks.get id = some t) : ∃ u, w'.fam.tasks.get id = some u ∧ t.rev ≤ u.rev ∧
      (t.terminal.isSome = true → u.terminal = t.terminal ∧ u.slash = t.slash) := by
  cases h with
  | submit h =>
    obtain ⟨cm, ⟨_, rfl⟩ | ⟨st, f, rfl⟩⟩ := (Submit.exec_ok_iff ..).1 h
    · exact ⟨t, ht, Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩
    · rename_i r
      have : ¬ r.ticket = id := fun he => by rw [← he, f.ticket] at ht; cases ht
      exact ⟨t, by simp [submitted, this, ht], Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩
  | act h =>
    obtain ⟨hq, hn, u, hu, ⟨_, rfl⟩ | ⟨hk, y, hy, rfl⟩⟩ := (Act.exec_ok_iff ..).1 h
    · exact ⟨t, ht, Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩
    · rename_i q
      by_cases hid : q.ticket = id
      · rw [hid, ht] at hu; cases hu
        obtain ⟨st, f⟩ := act_facts hy (slash_none (ok.tasks _ _ ht).1)
        refine ⟨y.1, by simp [acted, hid], by rw [f.nextRev]; omega, fun hs => ?_⟩
        rw [f.live] at hs; simp at hs
      · exact ⟨t, by simp [acted, hid, ht], Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩
  | appeal h =>
    obtain ⟨hq, hn, u, hu, ⟨_, rfl⟩ | ⟨hk, y, hy, rfl⟩⟩ := (Appeal.exec_ok_iff ..).1 h
    · exact ⟨t, ht, Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩
    · rename_i q _ _
      by_cases hid : q.ticket = id
      · rw [hid, ht] at hu; cases hu
        obtain ⟨st, sl, _, _, _, _, _, h1, _, _, h4, h5, _⟩ := appeal_facts hy
        exact ⟨y.1, by simp [acted, hid], by rw [h1]; omega, fun _ => ⟨h4, h5⟩⟩
      · exact ⟨t, by simp [acted, hid, ht], Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩
  | other h1 _ _ => exact ⟨t, by rw [h1]; exact ht, Nat.le_refl _, fun _ => ⟨rfl, rfl⟩⟩

end Iroha.Isi.SorafsPin.Repair

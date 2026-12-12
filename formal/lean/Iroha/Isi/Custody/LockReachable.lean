import Iroha.Isi.Custody.LockOpening

/-! Temporal properties of the eight native lock handlers' shared projection. Histories count
the amount charged to the retained lock by each successful draw and refund. The FI sweep, when
present, is separately charged to the beneficiary and is excluded from both counts. -/
namespace Iroha.Isi.Custody.Locks

def rows (w : World State) := w.fam.escrow.tables.rows

theorem recordOpening_rows {s s' p} (h : recordOpening s p = some s') :
    s'.escrow.tables.rows = Escrow.put s.escrow.tables.rows p.row.id (some p.row) := by
  cases hw : writeRow s p.row (some p.capture) with
  | none => simp [recordOpening,hw] at h
  | some t =>
    cases hc : p.control <;> simp [recordOpening,hw,hc] at h <;> subst s' <;> exact write_rows (s' := t) hw

theorem opened_rows {w w' : World State} {a i o} (h : (openLock a i o).run w = .ok ((),w')) :
    rows w i.id = none ∧ rows w' = Escrow.put (rows w) i.id (some (opening w.fam (source a o) i)) := by
  obtain ⟨p,hp,_,_,_,_,s,hs,rfl⟩ := open_ok.mp h
  obtain ⟨hn,hr,_⟩ := prepareOpen_shape hp
  exact ⟨hn,by simpa [rows,hr,opening] using recordOpening_rows hs⟩

theorem mutated_rows {w w' : World State} {a c id m}
    (h : (mutate a c id m).run w = .ok ((),w')) :
    ∃ r r', rows w id = some r ∧ r.status = .locked ∧
      successor r w.fam.escrow.context.now m = some r' ∧
      rows w' = Escrow.put (rows w) r'.id (some r') := by
  obtain ⟨p,hp,_,_,r,hr,s,hs,rfl⟩ := mutate_ok.mp h
  obtain ⟨_,_,_,hrow,_,_,_,_,hlocked,_⟩ := plan_ok.mp hp
  exact ⟨_,r,hrow,hlocked,hr,write_rows hs⟩

/-- A single committed instruction of either lock corridor. -/
inductive Step : World State → World State → Prop where
  | opening {a i o w w'} : (openLock a i o).run w = .ok ((),w') → Step w w'
  | mutation {a c id m w w'} : (mutate a c id m).run w = .ok ((),w') → Step w w'

def Keyed (w : World State) : Prop := ∀ id r, rows w id = some r → r.id = id

theorem Step.keyed {w w'} (step : Step w w') (hk : Keyed w) : Keyed w' := by
  intro id r hr
  cases step with
  | opening h =>
    obtain ⟨_,hw⟩ := opened_rows h
    rw [hw] at hr
    unfold Escrow.put at hr
    split at hr
    · cases hr; simp_all [Locks.opening]
    · exact hk _ _ hr
  | mutation h =>
    obtain ⟨_,r',_,_,_,hw⟩ := mutated_rows h
    rw [hw] at hr
    unfold Escrow.put at hr
    split at hr
    · cases hr; symm; assumption
    · exact hk _ _ hr

theorem Step.terminal {w w'} {id r} (step : Step w w') (hk : Keyed w)
    (hr : rows w id = some r) (ht : r.status ≠ .locked) : rows w' id = some r := by
  cases step with
  | opening h =>
    obtain ⟨hn,hw⟩ := opened_rows h
    rw [hw]
    unfold Escrow.put
    split <;> simp_all
  | mutation h =>
    obtain ⟨prev,r',hp,hst,hs,hw⟩ := mutated_rows h
    obtain ⟨hid,_,_⟩ := successor_budget hs
    have hk' := hk _ _ hp
    rw [hw]
    unfold Escrow.put
    split <;> grind

/-- The value is an accounting history, outside the consensus state. -/
structure Totals where
  draws : Nat := 0
  refunds : Nat := 0

def Totals.record (z : Totals) (m : Mode) (r : Escrow.Row) : Totals := match m with
  | .draw q _ => {z with draws := z.draws + q}
  | .cancel _ | .expire => {z with refunds := z.refunds + r.remaining}

theorem Totals.added (z : Totals) (m : Mode) (r : Escrow.Row) :
    (z.record m r).draws + (z.record m r).refunds = z.draws + z.refunds + debit r m := by
  cases m <;> simp [Totals.record,debit] <;> omega

/-- Every prefix starts with empty retained rows and counts one debit for each committed
mutation. The input row is obtained from the actual prior state. -/
inductive History : World State → (Escrow.Id → Totals) → Prop where
  | empty (w : World State) (h : ∀ i, rows w i = none) : History w (fun _ => {})
  | opened {w w' z a i o} (prior : History w z) (h : (openLock a i o).run w = .ok ((),w')) :
    History w' (Escrow.put z i.id {})
  | changed {w w' z a c id m r} (prior : History w z) (read : rows w id = some r)
      (h : (mutate a c id m).run w = .ok ((),w')) :
    History w' (Escrow.put z id ((z id).record m r))

/-- In every reachable state and at every identifier the original funded amount equals its
remaining obligation plus all cumulative draws and refunds charged to the lock. -/
theorem History.budget {w z} (hist : History w z) :
    Keyed w ∧ ∀ id r, rows w id = some r → (z id).draws + (z id).refunds + r.remaining = r.amount := by
  induction hist with
  | empty w h =>
    exact ⟨fun i _ hr => by simp [h i] at hr,fun i _ hr => by simp [h i] at hr⟩
  | @opened w w' z a i o prior h ih =>
    refine ⟨(Step.opening h).keyed ih.1,?_⟩
    intro id r hr
    rw [(opened_rows h).2] at hr
    by_cases hi : id = i.id
    · simp [Escrow.put,hi] at hr ⊢
      subst r
      simp [opening]
    · simp [Escrow.put,hi] at hr ⊢
      exact ih.2 _ _ hr
  | @changed w w' z a c id m r prior read h ih =>
    refine ⟨(Step.mutation h).keyed ih.1,?_⟩
    obtain ⟨pr,nxt,hp,_,hs,hw⟩ := mutated_rows h
    rw [read] at hp
    cases hp
    obtain ⟨hid,hq,hremaining⟩ := successor_budget hs
    have hk := ih.1 _ _ read
    intro k after ha
    rw [hw] at ha
    by_cases heq : k = id
    · subst k
      simp [Escrow.put,hid,hk] at ha
      subst after
      simp [Escrow.put,Totals.added,hq]
      have := ih.2 _ _ read
      omega
    · simp [Escrow.put,hid,hk,heq] at ha ⊢
      exact ih.2 _ _ ha

/-- Terminal finality persists through arbitrarily many later openings and mutations of other
locks. No new lock at the same ID, or future controller frame, can reopen the settled row. -/
inductive Follows : World State → World State → Prop where
  | refl w : Follows w w
  | next {w t u} : Follows w t → Step t u → Follows w u

theorem Follows.terminal {w w' id r} (steps : Follows w w') (hk : Keyed w)
    (hr : rows w id = some r) (ht : r.status ≠ .locked) : rows w' id = some r := by
  suffices Keyed w' ∧ rows w' id = some r from this.2
  induction steps with
  | refl => exact ⟨hk,hr⟩
  | next _ step ih =>
    obtain ⟨hk',hr'⟩ := ih
    exact ⟨step.keyed hk',step.terminal hk' hr' ht⟩

end Iroha.Isi.Custody.Locks

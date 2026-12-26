import Iroha.Isi.SorafsMarket.Replication.Authority
import Iroha.Isi.SorafsMarket.Replication.Issue
import Iroha.Isi.SorafsMarket.Replication.Complete

/-!
# SoraFS replication orders: every reachable record is canonical

In every reachable state each stored order passes the complete stored-record validation: it is bound
to its identifier, completions are assigned, unique, inside the order window and at most the target,
and the status is exactly the one the completions imply.
-/

namespace Iroha.Isi.SorafsMarket.Replication

def Good (s : State) : Prop :=
  ∀ id r, s.orders.get id = some r → r.id = id ∧ r.valid s.syntaxOk = true

theorem ascending_append {l : List Completion} {c : Completion} (h : ascending l = true)
    (hc : l.getLast?.all (fun p => decide (p.epoch ≤ c.epoch)) = true) :
    ascending (l ++ [c]) = true := by
  induction l with
  | nil => rfl
  | cons a t ih =>
    cases t with
    | nil => simpa [ascending] using hc
    | cons b t =>
      simp only [ascending, Bool.and_eq_true] at h
      have := ih h.2 (by simpa using hc)
      simp only [List.cons_append, ascending, Bool.and_eq_true]
      exact ⟨h.1, by simpa using this⟩

theorem Good.put {s s' : State} {k : Nat} {n : Rec} (hg : Good s)
    (ho : s'.orders = s.orders.put k n) (hx : s'.syntaxOk = s.syntaxOk) (hk : n.id = k)
    (hv : n.valid s.syntaxOk = true) : Good s' := by
  intro id r hr
  rw [ho, Table.get_put] at hr
  by_cases h : k = id
  · rw [if_pos h] at hr; cases hr; rw [hx]; exact ⟨hk.trans h, hv⟩
  · rw [if_neg h] at hr; rw [hx]; exact hg id r hr

theorem Good.issue {a i} {w w' : World State} (hg : Good w.fam)
    (h : (Issue.exec a i).run w = .ok ((), w')) : Good w'.fam := by
  obtain ⟨_, _, _, _, _, _, hv, hid, h1, h2, p, _, hp, _, ha, rfl⟩ := (Issue.ok_iff ..).1 h
  refine hg.put (k := i.id) (n := i.record a p) rfl rfl rfl ?_
  have hcid : i.order.cid = p.cid := by
    simp only [Issue.pinOk, Bool.and_eq_true, beq_iff_eq] at hp
    exact hp.1.1.2
  have ht : i.order.target ≠ 0 := by
    simp only [Order.valid, Bool.and_eq_true, bne_iff_ne, ne_eq] at hv
    exact hv.1.1.1.1.1.1.1.1.1.2
  have hm : (i.musubi != some 0) = true := by
    unfold Issue.archiveOk at ha
    cases hmm : i.musubi with
    | none => rfl
    | some m =>
      rw [hmm] at ha
      cases hg2 : w.fam.archives.get m with
      | none => simp [hg2] at ha
      | some x =>
        simp only [hg2, Bool.and_eq_true] at ha
        simpa using ha.2
  simp only [Rec.valid, Issue.record, hv, hid, hcid, h1, h2, hm, beq_self_eq_true, Bool.true_and,
    List.length_nil, Nat.zero_le, decide_true, List.all_nil, List.map_nil, List.nodup_nil, ascending,
    Rec.lifecycle]
  simp; omega

theorem Good.revise {a r} {w w' : World State} (hg : Good w.fam)
    (h : (Revise.exec a r).run w = .ok ((), w')) : Good w'.fam := by
  obtain ⟨_, _, _, h0, hn, o, ho, _, _, hs, hd, hv, _, hv2, _, rfl⟩ := (Revise.ok_iff ..).1 h
  have hd : o.done = [] := List.isEmpty_iff.1 hd
  obtain ⟨hid, _⟩ := hg _ _ ho
  refine hg.put (k := r.id) rfl rfl hid ?_
  simp only [Rec.valid, Bool.and_eq_true, beq_iff_eq, bne_iff_ne, ne_eq] at hv ⊢
  obtain ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨_, e1⟩, e2⟩, e3⟩, e4⟩, e5⟩, _⟩, e7⟩, _⟩, _⟩, _⟩, _⟩, _⟩ := hv
  have ht : (r.order o.order).target ≠ 0 := by
    simp only [Order.valid, Bool.and_eq_true, bne_iff_ne, ne_eq] at hv2
    exact hv2.1.1.1.1.1.1.1.1.1.2
  refine ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨hv2, e1⟩, e2⟩, e3⟩, e4⟩, e5⟩, by omega⟩, e7⟩, by simp [hd]⟩, by simp [hd]⟩,
    by simp [hd]⟩, by simp [hd, ascending]⟩, ?_⟩
  simp only [Rec.lifecycle, hs, hd, List.length_nil, decide_eq_true_eq]
  omega

theorem Good.complete {x a c} {w w' : World State} (hg : Good w.fam)
    (h : (Complete.exec x a c).run w = .ok ((), w')) : Good w'.fam := by
  obtain ⟨_, _, _, hau, han, r, hr, hv, hrev, has, hacc, rfl⟩ := (Complete.ok_iff ..).1 h
  obtain ⟨hid, _⟩ := hg _ _ hr
  cases hf : r.done.find? (·.provider == c.provider) with
  | some old => simpa [Complete.after, hf] using hg
  | none =>
    have hb := Complete.bounded h hr hf
    simp only [Complete.accepted, hf, Complete.admitted, Bool.and_eq_true, beq_iff_eq] at hacc
    obtain ⟨⟨⟨⟨⟨⟨⟨⟨_, hsig⟩, _⟩, hs⟩, _⟩, _⟩, _⟩, _⟩, hlast⟩ := hacc
    refine hg.put (k := c.order) (n := c.next a r) (by simp [Complete.after, hf])
      (by simp [Complete.after, hf]) hid ?_
    simp only [Rec.valid, Bool.and_eq_true] at hv ⊢
    obtain ⟨⟨⟨⟨⟨hbase, hlen⟩, hall⟩, hnd⟩, hasc⟩, hlife⟩ := hv
    simp only [Rec.lifecycle, hs, decide_eq_true_eq] at hlife
    refine ⟨⟨⟨⟨⟨hbase, ?_⟩, ?_⟩, ?_⟩, ?_⟩, ?_⟩
    · simpa using hb.2.2.2.2.1
    · simp only [Complete.next, List.all_append, Bool.and_eq_true, List.all_cons, List.all_nil,
        Bool.and_true]
      refine ⟨hall, ?_⟩
      simp only [Anchor.committed, Bool.and_eq_true] at han
      simp only [Completion.ok, Complete.record, has, hau, han.1, hsig, hrev, beq_self_eq_true,
        hb.1, hb.2.1, and_self, decide_true, Bool.and_true]
    · simp only [Complete.next, List.map_append, List.map_cons, List.map_nil, Complete.record,
        decide_eq_true_eq] at hnd ⊢
      rw [List.nodup_append]
      refine ⟨hnd, by simp, ?_⟩
      intro p hp q hq e
      simp only [List.mem_singleton] at hq
      subst hq
      obtain ⟨y, hy, rfl⟩ := List.mem_map.1 hp
      have := List.find?_eq_none.1 hf y hy
      simp [e] at this
    · exact ascending_append hasc (by simpa [Complete.record] using hlast)
    · simp only [Complete.next, Rec.lifecycle]
      by_cases ht : (r.done ++ [c.record a]).length = r.order.target
      · simp only [ht, beq_self_eq_true, if_true]
        simp [Complete.record]
      · simp only [beq_iff_eq, ht, if_false, hs, decide_eq_true_eq]
        have := hb.2.2.2.2.1
        simp only [Complete.next] at this
        omega

theorem Good.expire {M x a e} {w w' : World State} (hg : Good w.fam)
    (h : (Expire.exec M x a e).run w = .ok ((), w')) : Good w'.fam := by
  obtain ⟨_, r, hr, hso, s', hacc, rfl⟩ := (Expire.ok_iff ..).1 h
  obtain ⟨hid, _⟩ := hg _ _ hr
  simp only [Expire.sound, Bool.and_eq_true] at hso
  have hv := hso.1
  unfold Expire.accepted at hacc
  split at hacc
  · rw [hacc]; exact hg
  · obtain ⟨hs, hd, _, hn⟩ := hacc
    have key : s'.orders = w.fam.orders.put e.order { r with status := .expired e.epoch } ∧
        s'.syntaxOk = w.fam.syntaxOk := by
      unfold Expire.next at hn
      cases hl : e.location w.fam with
      | none => simp only [hl, Option.some.injEq] at hn; subst hn; exact ⟨rfl, rfl⟩
      | some k =>
        simp only [hl, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
          Option.some.injEq] at hn
        obtain ⟨_, _, _, _, rfl⟩ := hn
        exact ⟨rfl, rfl⟩
    refine hg.put key.1 key.2 hid ?_
    simp only [Rec.valid, Bool.and_eq_true] at hv ⊢
    obtain ⟨hbase, hlife⟩ := hv
    simp only [Rec.lifecycle, hs, decide_eq_true_eq] at hlife
    refine ⟨hbase, ?_⟩
    simp [Rec.lifecycle, hlife, hd]

/-- Any instruction of this family, or any outside step that leaves orders alone. -/
inductive Step : World State → World State → Prop where
  | setAuth {w w'} (a pid ex next) (h : (SetAuth.exec a pid ex next).run w = .ok ((), w')) : Step w w'
  | revoke {w w'} (a pid ex) (h : (Revoke.exec a pid ex).run w = .ok ((), w')) : Step w w'
  | issue {w w'} (a i) (h : (Issue.exec a i).run w = .ok ((), w')) : Step w w'
  | revise {w w'} (a r) (h : (Revise.exec a r).run w = .ok ((), w')) : Step w w'
  | complete {w w'} (x a c) (h : (Complete.exec x a c).run w = .ok ((), w')) : Step w w'
  | expire {w w'} (M x a e) (h : (Expire.exec M x a e).run w = .ok ((), w')) : Step w w'
  | outside {w w' : World State} (h : w'.fam.orders = w.fam.orders)
      (hx : w'.fam.syntaxOk = w.fam.syntaxOk) : Step w w'

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

theorem reachable_good {init w : World State} (h0 : init.fam.orders = []) (h : Reach init w) :
    Good w.fam := by
  induction h with
  | init => intro id r hr; rw [h0] at hr; cases hr
  | step _ hs ih =>
    cases hs with
    | setAuth a pid ex next h =>
      obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := (SetAuth.ok_iff ..).1 h
      intro id r hr
      simp only [SetAuth.after] at hr ⊢
      split at hr <;> split <;> exact ih id r hr
    | revoke a pid ex h =>
      obtain ⟨_, _, _, _, _, _, _, rfl⟩ := (Revoke.ok_iff ..).1 h
      exact ih
    | issue a i h => exact ih.issue h
    | revise a r h => exact ih.revise h
    | complete x a c h => exact ih.complete h
    | expire M x a e h => exact ih.expire h
    | outside h hx => intro id r hr; rw [h] at hr; rw [hx]; exact ih id r hr

end Iroha.Isi.SorafsMarket.Replication

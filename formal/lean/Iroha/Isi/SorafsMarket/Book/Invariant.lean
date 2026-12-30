import Iroha.Isi.SorafsMarket.Book.Reachable

/-! # SoraFS orderbook: the invariant over all reachable states -/

namespace Iroha.Isi.SorafsMarket.Book

/-- Nonces only advance, signed orders never change or grow, receipts and journal entries are never
replaced. -/
structure Grows (s s' : State) : Prop where
  nonces : ∀ a n, s.nonces.get a = some n → ∃ n', s'.nonces.get a = some n' ∧ n ≤ n'
  orders : Sized s.orders s'.orders
  receipts : ∀ k r, s.receipts.get k = some r → s'.receipts.get k = some r
  journal : Journaled s s'

theorem Grows.refl (s : State) : Grows s s :=
  ⟨fun _ n h => ⟨n, h, Nat.le_refl _⟩, Sized.refl _, fun _ _ h => h,
    fun _ _ h => h, fun x h => ⟨x, h, Nat.le_refl _⟩⟩

theorem Grows.trans {a b c : State} (h1 : Grows a b) (h2 : Grows b c) : Grows a c where
  nonces x n h := by
    obtain ⟨n1, h, l1⟩ := h1.nonces x n h
    obtain ⟨n2, h, l2⟩ := h2.nonces x n1 h
    exact ⟨n2, h, Nat.le_trans l1 l2⟩
  orders := h1.orders.trans h2.orders
  receipts k r h := h2.receipts k r (h1.receipts k r h)
  journal := h1.journal.trans h2.journal

/-- Assemble one step: custody keeps `s` up to `m`, the records become `x`, then events go out. -/
theorem Grows.mk' {s m x s' : State} (hk : Keeps s m) (hj : Journaled x s')
    (he : x.events = m.events) (hh : x.head = m.head) (n1 : s'.nonces = x.nonces)
    (n2 : s'.orders = x.orders) (n3 : s'.receipts = x.receipts)
    (hn : ∀ a n, s.nonces.get a = some n → ∃ n', x.nonces.get a = some n' ∧ n ≤ n')
    (ho : Sized s.orders x.orders)
    (hr : ∀ k r, s.receipts.get k = some r → x.receipts.get k = some r) : Grows s s' where
  nonces a n h := by rw [n1]; exact hn a n h
  orders := by rw [n2]; exact ho
  receipts k r h := by rw [n3]; exact hr k r h
  journal := ⟨fun q e h => hj.1 q e (by rw [he, hk.events]; exact h),
    fun y hy => hj.2 y (by rw [hh, hk.head]; exact hy)⟩

theorem nonce_put {t : Table AccountId Nat} {a : AccountId} {n : Nat}
    (h : ∀ m, t.get a = some m → m < n) : ∀ x m, t.get x = some m →
    ∃ m', (t.put a n).get x = some m' ∧ m ≤ m' := by
  intro x m hx
  by_cases e : a = x
  · subst e; exact ⟨n, Table.get_put_same _ _ _, Nat.le_of_lt (h m hx)⟩
  · exact ⟨m, by rw [Table.get_put_ne _ _ e]; exact hx, Nat.le_refl _⟩

theorem nonceOk_lt {s : State} {a n} (h : s.nonceOk a n = true) :
    ∀ m, s.nonces.get a = some m → m < n := by
  intro m hm
  simp only [State.nonceOk, hm, Bool.and_eq_true, decide_eq_true_eq] at h
  exact h.2

theorem SetPolicy.grows {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨_, _, _, _, c, _, s, hs, rfl⟩ := (SetPolicy.ok_iff ..).1 h
  have hj := emit_journaled hs
  obtain ⟨n, h', rfl, _⟩ := emit_spec hs
  exact Grows.mk' (Keeps.refl _) hj rfl rfl rfl rfl rfl (fun _ n h => ⟨n, h, Nat.le_refl _⟩)
    (Sized.refl _) (fun _ _ h => h)

theorem Submit.grows {K b a x w w'} (h : (Submit.exec K b a x).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨_, _, p, _, _, ha, _, bd, _, hn, hno, c, _, c', _, _, m, hm, s, hs, rfl⟩ :=
    (Submit.ok_iff ..).1 h
  have hk := openIf_keeps hm
  have hj := emit_journaled hs
  obtain ⟨n, h', rfl, _⟩ := emit_spec hs
  subst ha
  refine Grows.mk' hk hj rfl rfl rfl rfl rfl ?_ ?_ (fun k r h => ?_)
  · show ∀ a n, _ → ∃ n', (m.fam.nonces.put _ _).get a = some n' ∧ _
    rw [hk.nonces]
    exact nonce_put (nonceOk_lt hno)
  · show Sized _ (m.fam.orders.put _ _)
    rw [hk.orders]
    exact Sized.put (fun r hr => by rw [hn] at hr; cases hr)
  · show m.fam.receipts.get k = some r
    rw [hk.receipts]; exact h

theorem CancelOrder.grows {K b a x w w'}
    (h : (CancelOrder.exec K b a x).run w = .ok ((), w')) : Grows w.fam w'.fam := by
  obtain ⟨_, _, _, p, _, r, hr, ha, _, hno, _, c, _, c', _, m, hm, s, hs, rfl⟩ :=
    (CancelOrder.ok_iff ..).1 h
  have hk := closeBid_keeps hm
  have hj := emit_journaled hs
  obtain ⟨n, h', rfl, _⟩ := emit_spec hs
  refine Grows.mk' hk hj rfl rfl rfl rfl rfl ?_ ?_ (fun k r h => ?_)
  · show ∀ a n, _ → ∃ n', (m.fam.nonces.put _ _).get a = some n' ∧ _
    rw [hk.nonces]
    exact nonce_put (nonceOk_lt hno)
  · show Sized _ (m.fam.orders.put _ _)
    rw [hk.orders]
    refine Sized.put (fun r' hr' => ?_)
    rw [(order_get hr).1] at hr'
    cases hr'
    exact ⟨rfl, Nat.le_refl _⟩
  · show m.fam.receipts.get k = some r
    rw [hk.receipts]; exact h

theorem Match.grows {K b a x w w'} (h : (Match.exec K b a x).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨p, st, ex, c, rev, os, hpl, hos, hsh⟩ := Match.no_overfill h
  obtain ⟨_, p', hp', _, r, hr, hd⟩ := (Match.ok_iff ..).1 h
  have hpp : active b w.fam x.digest = some p' := hp'
  unfold Match.Done at hd
  split at hd
  · obtain ⟨_, rfl⟩ := hd
    exact ⟨fun _ n h => ⟨n, h, Nat.le_refl _⟩, Sized.refl _, fun _ _ h => h,
      fun _ _ h => h, fun x h => ⟨x, h, Nat.le_refl _⟩⟩
  · have hr' := hr
    simp only [MatchArgs.plan, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at hr'
    obtain ⟨c0, _, _, _, rev0, _, os, hos, _, _, _, _, ⟨st0, ex0⟩, hpl0, rfl⟩ := hr'
    have hsh := planFills_shrinks hpl0
    simp only [settlePlan, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff,
      setFam_ok_iff] at hd
    obtain ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨_, rfl⟩, _, _, ⟨_, rfl⟩, _, w1, h1, _, w2, h2, w3, w4, ⟨e3, e4⟩,
      s, _, ⟨hs, rfl⟩, _, rfl⟩ := hd
    subst e3; subst e4
    have hk := (eachFill_keeps h1).trans (eachFilled_keeps h2)
    have hj := emits_journaled hs
    obtain ⟨v, h', rfl⟩ := emits_spec hs
    refine Grows.mk' hk hj rfl rfl rfl rfl rfl (fun a n h => ?_) ?_ (fun k r h => ?_)
    · exact ⟨n, by rw [← hk.nonces] at h; exact h, Nat.le_refl _⟩
    · rw [← hk.orders]
      refine Sized.putAll (Sized.refl _) (fun q hq => ?_)
      obtain ⟨r0, h0, e0, l0, _⟩ := hsh q (List.mem_filter.1 hq).1
      exact ⟨r0, by rw [hk.orders, e0]; exact loaded_mem hos r0 h0, e0, l0⟩
    · rw [← hk.receipts] at h; exact h

theorem Maintain.grows {K b a x w w'} (h : (Maintain.exec K b a x).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨_, p, _, _, r, hr, hd⟩ := (Maintain.ok_iff ..).1 h
  have hr' := hr
  simp only [MaintainArgs.plan, Option.bind_eq_bind, Option.bind_eq_some_iff,
    Option.some.injEq] at hr'
  obtain ⟨c, _, _, _, os, hos, y, hy, z, _, rfl⟩ := hr'
  have hsp := sweepOrders_spec hy
  unfold Maintain.Done at hd
  split at hd
  · rw [hd]; exact Grows.refl _
  · simp only [settleSweep, bind_ok_iff, view_ok_iff, expect_ok_iff, setFam_ok_iff] at hd
    obtain ⟨n, _, ⟨_, rfl⟩, _, _, ⟨rfl, rfl⟩, _, w1, h1, _, w2, h2, w3, w4, ⟨e3, e4⟩, s, _,
      ⟨hs, rfl⟩, _, rfl⟩ := hd
    subst e3; subst e4
    have hk := (eachExpired_keeps h1).trans (eachChannel_keeps h2)
    have hj := emits_journaled hs
    obtain ⟨v, h', rfl⟩ := emits_spec hs
    refine Grows.mk' hk hj rfl rfl rfl rfl rfl (fun a n h => ?_) ?_ (fun k r h => ?_)
    · exact ⟨n, by rw [← hk.nonces] at h; exact h, Nat.le_refl _⟩
    · rw [← hk.orders]
      refine Sized.putAll (Sized.refl _) (fun q hq => ?_)
      obtain ⟨r0, h0, rfl, _⟩ := hsp q hq
      exact ⟨r0, by rw [hk.orders]; exact loaded_mem hos r0 h0, rfl, Nat.le_refl _⟩
    · rw [← hk.receipts] at h; exact h

theorem Receipt.grows {K b a x w w'} (h : (Receipt.exec K b a x).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨_, p, _, c, hc, i, _, st, _, c', _, st', _, k, _, _, _, m, hm, s, hs, rfl⟩ :=
    (Receipt.ok_iff ..).1 h
  have hj := emit_journaled hs
  obtain ⟨n, hd, rfl, _⟩ := emit_spec hs
  refine Grows.mk' (Keeps.refl _) hj rfl rfl rfl rfl rfl (fun _ n h => ⟨n, h, Nat.le_refl _⟩)
    (Sized.refl _) (fun q r hq => ?_)
  have hn := (admitted_spec hc).2.2.2.2.2.2.1
  show (w.fam.receipts.put _ _).get q = some r
  rw [Table.get_put_ne _ _ (fun e => by rw [← e, hn] at hq; cases hq)]
  exact hq

inductive Step : World State → World State → Prop where
  | policy {w w'} (b a p) (h : (SetPolicy.exec b a p).run w = .ok ((), w')) : Step w w'
  | submit {w w'} (K b a x) (h : (Submit.exec K b a x).run w = .ok ((), w')) : Step w w'
  | cancel {w w'} (K b a x) (h : (CancelOrder.exec K b a x).run w = .ok ((), w')) : Step w w'
  | match_ {w w'} (K b a x) (h : (Match.exec K b a x).run w = .ok ((), w')) : Step w w'
  | maintain {w w'} (K b a x) (h : (Maintain.exec K b a x).run w = .ok ((), w')) : Step w w'
  | receipt {w w'} (K b a x) (h : (Receipt.exec K b a x).run w = .ok ((), w')) : Step w w'

theorem Step.grows {w w'} (h : Step w w') : Grows w.fam w'.fam := by
  cases h with
  | policy b a p h => exact SetPolicy.grows h
  | submit K b a x h => exact Submit.grows h
  | cancel K b a x h => exact CancelOrder.grows h
  | match_ K b a x h => exact Match.grows h
  | maintain K b a x h => exact Maintain.grows h
  | receipt K b a x h => exact Receipt.grows h

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

/-- Over any sequence of the six instructions: no nonce replay, no order growth, no second settlement
of a receipt and an append-only journal. -/
theorem reachable_grows {init w} (h : Reach init w) : Grows init.fam w.fam := by
  induction h with
  | init => exact Grows.refl _
  | step _ hs ih => exact ih.trans hs.grows

end Iroha.Isi.SorafsMarket.Book

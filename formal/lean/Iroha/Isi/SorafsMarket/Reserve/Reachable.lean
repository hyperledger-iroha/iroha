import Iroha.Isi.SorafsMarket.Reserve.Solvency

/-! # SoraFS reserve: the invariant over all reachable states -/

namespace Iroha.Isi.SorafsMarket.Reserve

theorem decided_spec {p s c m ap c2 cr} (h : decided p s c m ap = some (c2, cr)) :
    c2.terms = c.terms ∧ c2.principal = c.principal ∧
    (if ap = true then
      match m.kind with
      | .topUp => c2.balance = c.balance + m.amount
      | .withdrawal => c.principal = 0 ∧ c2.balance + m.amount = c.balance
     else c2.balance = c.balance) := by
  unfold decided at h
  cases ap
  · simp only [Bool.not_false, if_true, Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    exact ⟨rfl, rfl, rfl⟩
  · cases hk : m.kind with
    | topUp =>
      simp only [hk, Bool.not_true, Bool.false_eq_true, if_false, Option.map_eq_some_iff, xadd_some,
        Prod.mk.injEq] at h
      obtain ⟨_, ⟨_, _, rfl⟩, rfl, rfl⟩ := h
      exact ⟨rfl, rfl, rfl⟩
    | withdrawal =>
      simp only [hk, Bool.not_true, Bool.false_eq_true, if_false, Option.bind_eq_bind,
        Option.bind_eq_some_iff, chk_some, xsub_some, Account.debt, xadd_some, beq_iff_eq,
        Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨_, ⟨_, _, rfl⟩, _, h0, _, ⟨hle, _, _, rfl⟩, _, _, _, _, _, _, _, _, rfl, _⟩ := h
      refine ⟨rfl, rfl, by omega, ?_⟩
      show c.balance - m.amount + m.amount = c.balance
      omega

theorem Inv.decide {w w' : World State} {K b a d} (hi : Inv w)
    (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
    (h : (Decide.exec K b a d).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨_, p, hp, _, m, _, _, c, hc, _, c1, hc1, n, _, c2, cr, hdc, c', hc', l, hl, s, hs, rfl⟩ :=
    (Decide.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  obtain ⟨g1, g2, _, g4, _⟩ := accrued_spec hc1
  obtain ⟨d1, d2, d3⟩ := decided_spec hdc
  obtain ⟨hd, hh, rfl, hv, _⟩ := active_spec hp
  obtain ⟨u, hu, _, ht, _, hb, hpr, _⟩ := project_owner hc
  have hown : c'.terms.owner ≠ hd.policy.policy.custody := by
    rw [h1, d1]; show c1.terms.owner ≠ _; rw [g4, ht]; exact hi.owner hd _ u hh hu
  have hud := hi.debt _ u hu
  have e2 : c2.principal = u.principal := by rw [d2]; show c1.principal = _; rw [g1, hpr]
  have hne : hd.policy.policy.ownerKey c'.terms.owner ≠ hd.policy.policy.custodyKey :=
    fun e => hown (congrArg AssetKey.account e)
  have hc1b : c1.balance = u.balance := g2.trans hb
  unfold Decide.Moved at hl
  cases hap : d.approve with
  | false =>
    simp only [hap, Bool.not_false, if_true] at hl
    rw [hap] at d3
    have d3 : c2.balance = c1.balance := by simpa using d3
    refine hi.put hh (by rfl) rfl (emit_spec hs).1 hown (by omega) ?_
    rw [hu, hl]; simp only; omega
  | true =>
    simp only [hap, Bool.not_true, Bool.false_eq_true, if_false] at hl
    rw [hap] at d3
    cases hkind : m.kind with
    | topUp =>
      simp only [hkind] at hl
      have d3 : c2.balance = c1.balance + m.amount := by simpa [hkind] using d3
      have := hl.credit (hk hd hh) hne
      refine hi.put hh (by rfl) rfl (emit_spec hs).1 hown (by omega) ?_
      rw [hu]; simp only; omega
    | withdrawal =>
      simp only [hkind] at hl
      have d3 : c1.principal = 0 ∧ c2.balance + m.amount = c1.balance := by simpa [hkind] using d3
      have := hl.2.debit (hk hd hh) (fun e => hne e.symm)
      refine hi.put hh (by rfl) rfl (emit_spec hs).1 hown (by omega) ?_
      rw [hu]; simp only; omega

theorem Inv.register {w w' : World State} {b a d t} (hi : Inv w)
    (h : (Register.exec b a d t).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨p, hp, _, _, hne, o, _, _, hn, cap, _, s, hs, rfl⟩ := (Register.ok_iff ..).1 h
  obtain ⟨hd, hh, rfl, _, _⟩ := active_spec hp
  refine hi.put hh (by rfl) rfl (emit_spec hs).1 (by simpa [fresh] using hne) (Nat.le_refl _) ?_
  rw [hn]; simp [fresh]

theorem Inv.set {w w' : World State} {b a p} (hi : Inv w)
    (h : (SetPolicy.exec b a p).run w = .ok ((), w')) : Inv w' := by
  have hrev := fun x (hx : w.fam.head = some x) => SetPolicy.revision hx h
  obtain ⟨_, hv, _, _, _, _, _, _, _, _, s, hs, rfl⟩ := (SetPolicy.ok_iff ..).1 h
  obtain ⟨hrows, h', r, hh', _, _, _, hc⟩ := append_spec hs
  refine ⟨fun e => ?_, fun q hq => ?_, fun q x c hq hc2 => ?_, fun x c hc2 => ?_⟩
  · simp only [hh'] at e; cases e
  · simp only [hh', Option.some.injEq] at hq
    subst hq
    show Table.sum weight s.providers ≤ w.ledger.amount _
    rw [hrows.1]
    cases hh : w.fam.head with
    | none => rw [hi.empty hh]; exact Nat.zero_le _
    | some x =>
      rw [hh] at hc
      have e : h'.policy.policy.custodyKey = x.policy.policy.custodyKey := by
        rcases hc.2.2 with e | e
        · rw [e]
        · obtain ⟨_, e1, e2, _⟩ := hrev x hh
          rw [← Option.some.inj e]
          simp only [Policy.custodyKey, e1, e2]
      rw [e]; exact hi.solvent x hh
  · simp only [hh', Option.some.injEq] at hq
    subst hq
    simp only [hrows.1] at hc2
    cases hh : w.fam.head with
    | none => rw [hi.empty hh] at hc2; cases hc2
    | some x =>
      rw [hh] at hc
      have e : h'.policy.policy.custody = x.policy.policy.custody := by
        rcases hc.2.2 with e | e
        · rw [e]
        · rw [← Option.some.inj e]; exact (hrev x hh).2.2.1
      rw [e]; exact hi.owner x _ c hh hc2
  · simp only [hrows.1] at hc2
    exact hi.debt x c hc2

/-- Every instruction of the family, with its block and movement kernel. -/
inductive Step : World State → World State → Prop where
  | set {w w'} (b a p) (h : (SetPolicy.exec b a p).run w = .ok ((), w')) : Step w w'
  | register {w w'} (b a d t) (h : (Register.exec b a d t).run w = .ok ((), w')) : Step w w'
  | request {w w'} (b a r) (h : (Request.exec b a r).run w = .ok ((), w')) : Step w w'
  | decide {w w'} (K b a d) (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
      (h : (Decide.exec K b a d).run w = .ok ((), w')) : Step w w'
  | charge {w w'} (K b a c) (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
      (h : (Charge.exec K b a c).run w = .ok ((), w')) : Step w w'
  | advance {w w'} (b a c) (h : (Advance.exec b a c).run w = .ok ((), w')) : Step w w'
  | draw {w w'} (K b a d) (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
      (h : (Draw.exec K b a d).run w = .ok ((), w')) : Step w w'
  | repay {w w'} (K b a r) (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
      (h : (Repay.exec K b a r).run w = .ok ((), w')) : Step w w'
  | submit {w w'} (b a r) (h : (Submit.exec b a r).run w = .ok ((), w')) : Step w w'
  | judge {w w'} (b a d) (h : (Judge.exec b a d).run w = .ok ((), w')) : Step w w'
  /-- Anything else a transaction does: the custody debit guard keeps the custody balance, and the
  reserve namespace is written by reserve instructions only. -/
  | outside {w w' : World State} (hh : w'.fam.head = w.fam.head)
      (hp : w'.fam.providers = w.fam.providers)
      (hl : ∀ h, w.fam.head = some h → w.ledger.amount h.policy.policy.custodyKey ≤
        w'.ledger.amount h.policy.policy.custodyKey) : Step w w'

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

theorem Step.inv {w w' : World State} (hi : Inv w) (h : Step w w') : Inv w' := by
  cases h with
  | set b a p h => exact hi.set h
  | register b a d t h => exact hi.register h
  | request b a r h => exact hi.request h
  | decide K b a d hk h => exact hi.decide hk h
  | charge K b a c hk h => exact hi.charge hk h
  | advance b a c h => exact hi.advance h
  | draw K b a d hk h => exact hi.draw hk h
  | repay K b a r hk h => exact hi.repay hk h
  | submit b a r h => exact hi.submit h
  | judge b a d h => exact hi.judge h
  | outside hh hp hl =>
    refine ⟨fun e => by rw [hp]; exact hi.empty (hh ▸ e), fun q hq => ?_, fun q x c hq hc => ?_,
      fun x c hc => hi.debt x c (hp ▸ hc)⟩
    · rw [hp]; rw [hh] at hq; exact Nat.le_trans (hi.solvent q hq) (hl q hq)
    · rw [hh] at hq; rw [hp] at hc; exact hi.owner q x c hq hc

/-- Custody solvency, unowned custody and debt coverage in every reachable state. -/
theorem reachable_inv {init w : World State} (h0 : init.fam.head = none)
    (h1 : init.fam.providers = []) (h : Reach init w) : Inv w := by
  induction h with
  | init =>
    refine ⟨fun _ => h1, fun q hq => ?_, fun q x c hq _ => ?_, fun x c hc => ?_⟩
    · rw [h0] at hq; cases hq
    · rw [h0] at hq; cases hq
    · rw [h1] at hc; cases hc
  | step _ hs ih => exact hs.inv ih

/-- Custody always covers any single partition, so an approved withdrawal is never under-funded. -/
theorem reachable_covers {init w : World State} (h0 : init.fam.head = none)
    (h1 : init.fam.providers = []) (h : Reach init w) {hd : Head} (hh : w.fam.head = some hd)
    {pid : Nat} {c : Account} (hc : w.fam.providers.get pid = some c) :
    c.principal ≤ c.balance ∧ c.balance ≤ w.ledger.amount hd.policy.policy.custodyKey := by
  have hi := reachable_inv h0 h1 h
  exact ⟨hi.debt _ _ hc, Nat.le_trans (Table.le_sum weight _ _ _ hc) (hi.solvent _ hh)⟩

end Iroha.Isi.SorafsMarket.Reserve

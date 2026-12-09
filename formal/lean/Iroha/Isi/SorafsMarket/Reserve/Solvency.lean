import Iroha.Isi.SorafsMarket.Reserve.Decide
import Iroha.Isi.SorafsMarket.Reserve.Rent
import Iroha.Isi.SorafsMarket.Reserve.Credit
import Iroha.Isi.SorafsMarket.Reserve.Appeal

/-!
# SoraFS reserve: custody solvency in every reachable state

Every provider partition is backed by the pooled custody balance, outstanding principal never
exceeds the partition it funded, and no partition is owned by custody itself. The invariant holds
after any sequence of the ten reserve instructions and of outside steps that do not debit custody.
-/

namespace Iroha.Isi.SorafsMarket.Reserve

def weight (_ : Nat) (c : Account) : Nat := c.balance

structure Inv (w : World State) : Prop where
  empty : w.fam.head = none → w.fam.providers = []
  solvent : ∀ h, w.fam.head = some h →
    Table.sum weight w.fam.providers ≤ w.ledger.amount h.policy.policy.custodyKey
  owner : ∀ h pid c, w.fam.head = some h → w.fam.providers.get pid = some c →
    c.terms.owner ≠ h.policy.policy.custody
  debt : ∀ pid c, w.fam.providers.get pid = some c → c.principal ≤ c.balance

theorem active_spec {b s d p} (h : active b s d = some p) :
    ∃ hd, s.head = some hd ∧ p = hd.policy ∧ p.policy.valid = true ∧ p.digest = d := by
  simp only [active, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, beq_iff_eq,
    Option.some.injEq] at h
  obtain ⟨_, _, _, hr, q, hq, _, he, _, _, rfl⟩ := h
  refine ⟨q, hq, rfl, ?_, he⟩
  simp only [State.readable, hq, Bool.and_eq_true] at hr
  exact hr.1.1.1.1.1

theorem valid_split {p : Policy} (h : p.valid = true) : p.treasury ≠ p.custody := by
  simp only [Policy.valid, Bool.and_eq_true, bne_iff_ne, ne_eq] at h
  exact fun e => h.1.1.1.1.2 e.symm

theorem advance_spec {a : Account} {now n} (h : a.advance now = some n) :
    n.terms = a.terms ∧ n.balance = a.balance ∧ n.principal = a.principal ∧
    n.revision = a.revision + 1 ∧ n.digest = a.digest ∧ n.moves = a.moves ∧ n.cap = a.cap := by
  simp only [Account.advance, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq] at h
  obtain ⟨_, _, _, _, _, ⟨_, rfl⟩, rfl⟩ := h
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Writing one provider row preserves the invariant when custody covers the partition change. -/
theorem Inv.put {w : World State} {s s' : State} {l : Ledger} {z : Authz} {b pid n h}
    (hi : Inv w) (hh : w.fam.head = some h) (hs : s.head = w.fam.head)
    (hp : s.providers = w.fam.providers.put pid n) (ha : Appended b s s' none)
    (ho : n.terms.owner ≠ h.policy.policy.custody) (hd : n.principal ≤ n.balance)
    (hb : w.ledger.amount h.policy.policy.custodyKey + n.balance ≤
      l.amount h.policy.policy.custodyKey +
        (match w.fam.providers.get pid with | some u => u.balance | none => 0)) :
    Inv ⟨l, z, s'⟩ := by
  obtain ⟨hrows, h', r, hh', _, _, _, hc⟩ := ha
  have hpol : h'.policy = h.policy := by
    rw [hs, hh] at hc
    rcases hc.2.2 with e | e
    · exact e
    · cases e
  have hpr : s'.providers = w.fam.providers.put pid n := by rw [hrows.1, hp]
  refine ⟨fun e => ?_, fun q hq => ?_, fun q x c hq hc2 => ?_, fun x c hc2 => ?_⟩
  · simp only [hh'] at e; cases e
  · simp only [hh', Option.some.injEq] at hq
    subst hq
    show Table.sum weight s'.providers ≤ _
    rw [hpr, hpol]
    have h1 := Table.sum_put weight w.fam.providers pid n
    have h2 := hi.solvent h hh
    show _ ≤ l.amount h.policy.policy.custodyKey
    cases hg : w.fam.providers.get pid with
    | none => rw [hg] at h1 hb; simp only [weight] at h1 hb h2 ⊢; omega
    | some u => rw [hg] at h1 hb; simp only [weight] at h1 hb h2 ⊢; omega
  · simp only [hh', Option.some.injEq] at hq
    subst hq
    rw [hpol]
    simp only [hpr, Table.get_put] at hc2
    by_cases hx : pid = x
    · rw [if_pos hx] at hc2; cases hc2; exact ho
    · rw [if_neg hx] at hc2; exact hi.owner h x c hh hc2
  · simp only [hpr, Table.get_put] at hc2
    by_cases hx : pid = x
    · rw [if_pos hx] at hc2; cases hc2; exact hd
    · rw [if_neg hx] at hc2; exact hi.debt x c hc2

/-- The common shape of a successful provider mutation that leaves the ledger's custody alone. -/
theorem Inv.same {w : World State} {s s' : State} {l : Ledger} {z : Authz} {b pid n p} {o : Account}
    (hi : Inv w) {d : Nat} (hact : active b w.fam d = some p) (hpj : project p w.fam pid = some o)
    (hs : s.head = w.fam.head) (hp : s.providers = w.fam.providers.put pid n)
    (ha : Appended b s s' none) (ht : n.terms = o.terms) (hb : n.balance = o.balance)
    (hpr : n.principal ≤ o.principal)
    (hl : w.ledger.amount p.policy.custodyKey ≤ l.amount p.policy.custodyKey) :
    Inv ⟨l, z, s'⟩ := by
  obtain ⟨h, hh, rfl, _, _⟩ := active_spec hact
  obtain ⟨u, hu, _, ht', _, hb', hp', _⟩ := project_owner hpj
  refine hi.put hh hs hp ha ?_ ?_ ?_
  · rw [ht, ht']; exact hi.owner h pid u hh hu
  · have := hi.debt pid u hu; omega
  · rw [hu]; simp only; omega

theorem Inv.request {w w' : World State} {b a r} (hi : Inv w)
    (h : (Request.exec b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨p, hp, _, _, _, c, hc, _, _, _, n, _, c', hc', s, hs, rfl⟩ := (Request.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  exact hi.same hp hc (by rfl) rfl (emit_spec hs).1 h1 h2 (Nat.le_of_eq h3) (Nat.le_refl _)

theorem Inv.submit {w w' : World State} {b a r} (hi : Inv w)
    (h : (Submit.exec b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨p, hp, _, _, _, _, c, hc, _, _, _, n, _, c', hc', s, hs, rfl⟩ := (Submit.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  exact hi.same hp hc (by rfl) rfl (emit_spec hs).1 h1 h2 (Nat.le_of_eq h3) (Nat.le_refl _)

theorem Inv.judge {w w' : World State} {b a r} (hi : Inv w)
    (h : (Judge.exec b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨_, p, hp, _, m, _, _, c, hc, _, n, _, c', hc', s, hs, rfl⟩ := (Judge.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  exact hi.same hp hc (by rfl) rfl (emit_spec hs).1 h1 h2 (Nat.le_of_eq h3) (Nat.le_refl _)

theorem Inv.advance {w w' : World State} {b a r} (hi : Inv w)
    (h : (Advance.exec b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨p, hp, _, c, hc, _, m, hm, c', hc', s, hs, rfl⟩ := (Advance.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  simp only [Advance.next, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hm
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, x, hx, rfl⟩ := hm
  obtain ⟨g1, g2, _, g4, _⟩ := accrued_spec hx
  exact hi.same hp hc (by rfl) rfl (emit_spec hs).1 (h1.trans g4) (h2.trans g2)
    (Nat.le_of_eq (h3.trans g1)) (Nat.le_refl _)

theorem Inv.charge {w w' : World State} {K b a r} (hi : Inv w)
    (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
    (h : (Charge.exec K b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨_, p, hp, _, c, hc, _, m, rent, hm, c', hc', l, hl, s, hs, rfl⟩ := (Charge.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  obtain ⟨_, _, g1, g2, g3, _⟩ := Charge.anchor hm
  refine hi.same hp hc (by rfl) rfl (emit_spec hs).1 (h1.trans g3) (h2.trans g1)
    (Nat.le_of_eq (h3.trans g2)) ?_
  obtain ⟨hd, hh, rfl, _, _⟩ := active_spec hp
  obtain ⟨u, hu, _, ht, _⟩ := project_owner hc
  unfold PaidUnlessZero at hl
  split at hl
  · rw [hl]; exact Nat.le_refl _
  · refine hl.other (hk hd hh) (fun e => ?_)
    have : c'.terms.owner = hd.policy.policy.custody := congrArg AssetKey.account e
    rw [h1, g3, ht] at this
    exact hi.owner hd _ u hh hu this

theorem Inv.repay {w w' : World State} {K b a r} (hi : Inv w)
    (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
    (h : (Repay.exec K b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨_, p, hp, c, hc, _, _, m, hm, c', hc', l, hl, s, hs, rfl⟩ := (Repay.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  obtain ⟨x, hx, _, g2, g3, _⟩ := Repay.exact hm
  have g4 : m.terms = c.terms := by
    simp only [Repay.next, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hm
    obtain ⟨y, hy, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := hm
    exact (accrued_spec hy).2.2.2.1
  refine hi.same hp hc (by rfl) rfl (emit_spec hs).1 (h1.trans g4) (h2.trans g2)
    (by omega) ?_
  obtain ⟨hd, hh, rfl, _, _⟩ := active_spec hp
  obtain ⟨u, hu, _, ht, _⟩ := project_owner hc
  refine hl.other (hk hd hh) (fun e => ?_)
  have : c'.terms.owner = hd.policy.policy.custody := congrArg AssetKey.account e
  rw [h1, g4, ht] at this
  exact hi.owner hd _ u hh hu this

theorem Inv.draw {w w' : World State} {K b a r} (hi : Inv w)
    (hk : ∀ h, w.fam.head = some h → K.Spares h.policy.policy.custodyKey)
    (h : (Draw.exec K b a r).run w = .ok ((), w')) : Inv w' := by
  obtain ⟨_, p, hp, _, c, hc, _, m, hm, c', hc', l, hl, s, hs, rfl⟩ := (Draw.ok_iff ..).1 h
  obtain ⟨h1, h2, h3, _⟩ := advance_spec hc'
  simp only [Draw.next, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, xadd_some,
    Option.some.injEq] at hm
  obtain ⟨x, hx, _, _, _, _, _, ⟨_, _, rfl⟩, _, ⟨_, _, rfl⟩, rfl⟩ := hm
  obtain ⟨g1, g2, _, g4, _⟩ := accrued_spec hx
  obtain ⟨hd, hh, rfl, hv, _⟩ := active_spec hp
  obtain ⟨u, hu, _, ht, _, hb, hpr, _⟩ := project_owner hc
  have hcr := hl.credit (hk hd hh) (fun e => valid_split hv (congrArg AssetKey.account e))
  refine hi.put hh (by rfl) rfl (emit_spec hs).1 ?_ ?_ ?_
  · rw [h1]; show x.terms.owner ≠ _; rw [g4, ht]; exact hi.owner hd _ u hh hu
  · rw [h2, h3]; have := hi.debt _ u hu; simp only; omega
  · rw [hu, h2]; simp only; omega

end Iroha.Isi.SorafsMarket.Reserve

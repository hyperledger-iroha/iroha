import Iroha.Isi.Governance.SccpInit

/-! The message registers over every SCCP instruction that can touch them: an inbound message is
applied at most once, and an outbound message only moves recorded → voided → refunded or stranded. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

theorem claim_outbound (s : State P) (n r f : Nat) : (claim s n r f).outbound = s.outbound := by
  unfold claim; split
  · split <;> rfl
  · rfl

theorem rev_setRev_nonce (s : State P) (n r n' r' : Nat) (f : Rev → Rev) (hf : ∀ x, (f x).nonce = x.nonce) :
    (rev (setRev s n r f) n' r').map Rev.nonce = (rev s n' r').map Rev.nonce := by
  unfold setRev
  cases ht : s.routes.get n with
  | none => rfl
  | some t =>
    dsimp only
    cases hx : t.revs.get r with
    | none => rfl
    | some x =>
      dsimp only
      unfold rev
      simp only [Table.get_set]
      by_cases hn : n' = n
      · subst hn
        simp only [if_true, ht, Option.bind_some, Table.get_set]
        by_cases hr : r' = r
        · subst hr; simp [hx, hf]
        · simp [hr]
      · simp only [hn, if_false]

theorem outId_congr (e : Env P) (s s' : State P) (n r q : Nat) (a : AccountId) (x : Nat)
    (hr : (rev s' n r).map Rev.nonce = (rev s n r).map Rev.nonce) (hp : s'.params = s.params)
    (hn : s'.now = s.now) : outId e s' n r q a x = outId e s n r q a x := by
  unfold outId; rw [hr, hp, hn]

theorem setRev_params (s : State P) (n r : Nat) (f : Rev → Rev) : (setRev s n r f).params = s.params ∧
    (setRev s n r f).now = s.now := by
  unfold setRev; split
  · exact ⟨rfl, rfl⟩
  · split <;> exact ⟨rfl, rfl⟩

theorem credit_outId (e : Env P) (s : State P) (n r t q : Nat) (a : AccountId) (x : Nat) :
    outId e (credit (debit s n r q) n t q) n t q a x = outId e s n t q a x := by
  refine outId_congr _ _ _ _ _ _ _ _ ?_ ?_ ?_
  · unfold credit debit
    rw [rev_setRev_nonce _ _ _ _ _ _ (by intro; rfl), rev_setRev_nonce _ _ _ _ _ _ (by intro; rfl)]
  · unfold credit debit; rw [(setRev_params ..).1, (setRev_params ..).1]
  · unfold credit debit; rw [(setRev_params ..).2, (setRev_params ..).2]

theorem credit_outId' (e : Env P) (s : State P) (n r q : Nat) (a : AccountId) (x : Nat) :
    outId e (credit s n r q) n r q a x = outId e s n r q a x := by
  refine outId_congr _ _ _ _ _ _ _ _ ?_ ?_ ?_
  · unfold credit; rw [rev_setRev_nonce _ _ _ _ _ _ (by intro; rfl)]
  · unfold credit; rw [(setRev_params ..).1]
  · unfold credit; rw [(setRev_params ..).2]

/-- A settlement never changes an existing outbound record: a bounce writes a fresh identifier. -/
theorem settled_outbound {e : Env P} {i : Nat} {w w' : World (State P)} {b : Bool} (h : Settled e i w w' b)
    (j : Nat) (o : OutRec) (hj : w.fam.outbound j = some o) : w'.fam.outbound j = some o := by
  obtain ⟨m, hm, hc, ⟨p, l, _, rfl⟩, _⟩ := h
  cases hd : decideInbound e w.fam w.ledger i with
  | refuse x => exact hj
  | hold r new => exact hj
  | zero => simp only [inboundAfter, claim_outbound]; exact hj
  | release new q cs => simp only [inboundAfter, claim_outbound, setIn, decPending, debit, setRev_outbound]; exact hj
  | strand q =>
    simp only [inboundAfter, claim_outbound, setIn, decPending, debit, setRev_outbound, strand_outbound]; exact hj
  | bounce t q =>
    rw [hd] at hc
    have hok := hc (outboundOk e w.fam m.network t q (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) m.sender,
      .policy) (by simp [effectChecks])
    simp only [outboundOk, Bool.and_eq_true, Option.isNone_iff_eq_none] at hok
    have hfree : w.fam.outbound (outId e w.fam m.network t q
      (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) m.sender) = none := hok.2
    simp only [inboundAfter, claim_outbound, setIn, decPending, writeOutbound, setRev_outbound, credit_outId]
    have hne : j ≠ outId e { w.fam with pol := p } m.network t q
        (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) m.sender := fun he => by
      have : outId e { w.fam with pol := p } m.network t q
        (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) m.sender = outId e w.fam m.network t q
        (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) m.sender := rfl
      rw [he, this, hfree] at hj; cases hj
    rw [put_ne _ _ hne]
    simp only [credit, debit, setRev_outbound]
    exact hj

/-- What later states keep of the two registers. -/
structure Kept (s s' : State P) : Prop where
  inbound : ∀ i m, s.inbound i = some m → m.status.isPending = false → s'.inbound i = some m
  known : ∀ i m, s.inbound i = some m → ∃ m', s'.inbound i = some m'
  outbound : ∀ j o, s.outbound j = some o → ∃ o', s'.outbound j = some o' ∧ outRank o.status ≤ outRank o'.status ∧
    o'.amount = o.amount ∧ o'.nonce = o.nonce

theorem Kept.refl (s : State P) : Kept s s :=
  ⟨fun _ _ h _ => h, fun _ m h => ⟨m, h⟩, fun _ o h => ⟨o, h, Nat.le_refl _, rfl, rfl⟩⟩

theorem Kept.trans {s t u : State P} (h : Kept s t) (k : Kept t u) : Kept s u where
  inbound i m hm hp := k.inbound i m (h.inbound i m hm hp) hp
  known i m hm := by obtain ⟨m', h'⟩ := h.known i m hm; exact k.known i m' h'
  outbound j o ho := by
    obtain ⟨o₁, h₁, r₁, a₁, n₁⟩ := h.outbound j o ho
    obtain ⟨o₂, h₂, r₂, a₂, n₂⟩ := k.outbound j o₁ h₁
    exact ⟨o₂, h₂, Nat.le_trans r₁ r₂, a₂.trans a₁, n₂.trans n₁⟩

theorem kept_settled {e : Env P} {i : Nat} {w w' : World (State P)} {b : Bool} (h : Settled e i w w' b) :
    Kept w.fam w'.fam := by
  obtain ⟨m, st, hm, hp, hi, _⟩ := settled_record h
  refine ⟨fun j x hx ht => ?_, fun j x hx => ?_, fun j o ho => ⟨o, settled_outbound h j o ho, Nat.le_refl _, rfl, rfl⟩⟩
  · have hne : j ≠ i := fun he => by
      subst he; rw [hm] at hx; cases hx; rw [hp] at ht; cases ht
    rw [hi, put_ne _ _ hne]; exact hx
  · by_cases he : j = i
    · subst he; exact ⟨_, by rw [hi]; exact put_same ..⟩
    · exact ⟨x, by rw [hi, put_ne _ _ he]; exact hx⟩

theorem kept_refunded {e : Env P} {i : Nat} {may : Bool} {w w' : World (State P)} {b : Bool × Bool}
    (h : Refunded e i may w w' b) : Kept w.fam w'.fam := by
  obtain ⟨o, st, ho, hp, hout, hr, hin⟩ := refunded_record h
  refine ⟨fun j x hx _ => by rw [hin]; exact hx, fun j x hx => ⟨x, by rw [hin]; exact hx⟩, fun j x hx => ?_⟩
  by_cases he : j = i
  · subst he
    rw [ho] at hx; cases hx
    refine ⟨{ o with status := st }, by rw [hout]; simp, ?_, rfl, rfl⟩
    have h1 : outRank o.status = 1 := by
      cases hs : o.status <;> simp_all [OutStatus.refundPending, outRank]
    show outRank o.status ≤ outRank st
    rw [h1]; exact hr
  · exact ⟨x, by rw [hout, put_ne _ _ he]; exact hx, Nat.le_refl _, rfl, rfl⟩

end Iroha.Isi.Governance.Sccp

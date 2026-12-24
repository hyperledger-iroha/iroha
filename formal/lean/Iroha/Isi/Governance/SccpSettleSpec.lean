import Iroha.Isi.Governance.SccpSettle

/-! Exact effect of one settlement attempt, and the status machine of inbound messages. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

def PaidAll (e : Env P) (z : Authz) (n : Nat) (esc : AccountId) : List (AccountId × Nat) → P → Ledger → P → Ledger → Prop
  | [], p, l, p', l' => p' = p ∧ l' = l
  | c :: cs, p, l, p', l' => ∃ p₁ l₁, Paid e.kernel z .sccpRelease esc ⟨esc, e.asset n, .global⟩
      ⟨c.1, e.asset n, .global⟩ (c.2 * unit) p l p₁ l₁ ∧ PaidAll e z n esc cs p₁ l₁ p' l'

theorem payAll_ok (e : Env P) (n : Nat) (esc : AccountId) (cs : List (AccountId × Nat)) (w w' : World (State P))
    (u : Unit) : (payAll e n esc cs).run w = .ok (u, w') ↔
      ∃ p l, PaidAll e w.authz n esc cs w.fam.pol w.ledger p l ∧
        w' = ⟨l, w.authz, { w.fam with pol := p }⟩ := by
  induction cs generalizing w with
  | nil =>
    cases u
    simp only [payAll, pure_ok_iff, true_and, PaidAll]
    exact ⟨fun h => ⟨_, _, ⟨rfl, rfl⟩, by rw [h]⟩, fun ⟨p, l, ⟨hp, hl⟩, h⟩ => by rw [h, hp, hl]⟩
  | cons c cs ih =>
    simp only [payAll, bind_ok_iff, transfer_ok, PaidAll]
    constructor
    · rintro ⟨_, m, ⟨p₁, l₁, h₁, rfl⟩, h⟩
      obtain ⟨p, l, h₂, rfl⟩ := (ih _).1 h
      exact ⟨p, l, ⟨p₁, l₁, h₁, h₂⟩, rfl⟩
    · rintro ⟨p, l, ⟨p₁, l₁, h₁, h₂⟩, rfl⟩
      exact ⟨(), _, ⟨p₁, l₁, h₁, rfl⟩, (ih _).2 ⟨p, l, h₂, rfl⟩⟩

theorem payAll_within (c : Effects) (hf : c.fam = true) (hm : c.moves = true) (e : Env P) (n : Nat) (esc : AccountId)
    (cs : List (AccountId × Nat)) : (payAll e n esc cs).Within c := by
  induction cs with
  | nil => exact Prog.Within.pure _
  | cons x xs ih => exact Prog.Within.bind (transfer_within c hf hm _ _ _ _ _ _ _) (fun _ => ih)

/-- The accounts created before a credit. -/
def withAccounts (l : Ledger) : List AccountId → Ledger
  | [] => l
  | a :: as => withAccounts { l with account := fun x => if x = a then true else l.account x } as

theorem register_ok (as : List AccountId) (w w' : World (State P)) (u : Unit) :
    (register as).run w = .ok (u, w') ↔ w' = { w with ledger := withAccounts w.ledger as } := by
  induction as generalizing w with
  | nil => cases u; simp only [register, pure_ok_iff, true_and, withAccounts]
  | cons a as ih =>
    simp only [register, bind_ok_iff, ledger_ok_iff, LedgerEvent.apply, Except.ok.injEq,
      exists_eq_left', withAccounts]
    constructor
    · rintro ⟨_, m, rfl, h⟩; exact (ih _).1 h
    · intro h; exact ⟨(), _, rfl, (ih _).2 h⟩

theorem register_within (c : Effects) (hr : c.registers = true) (as : List AccountId) :
    (register as : Prog (State P) Unit).Within c := by
  induction as with
  | nil => exact Prog.Within.pure _
  | cons a as ih => exact Prog.Within.bind (Prog.Within.ledger _ hr) (fun _ => ih)

/-- One settlement attempt: the record, the decision's checks, at most one registration, the
decided credits out of escrow, and the decided table effect. -/
def Settled (e : Env P) (i : Nat) (w w' : World (State P)) (b : Bool) : Prop :=
  ∃ m, w.fam.inbound i = some m ∧
    let d := decideInbound e w.fam w.ledger i
    (∀ g ∈ effectChecks e m d w.fam, g.1 = true) ∧
    (∃ p l, PaidAll e w.authz m.network (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) (payouts d)
        w.fam.pol (withAccounts w.ledger (newAccount d)) p l ∧
      w' = ⟨l, w.authz, inboundAfter e i m d { w.fam with pol := p }⟩) ∧
    b = (match d with
      | .hold r new => m.status != .pending r || new.isSome
      | _ => true)

theorem settleInbound_ok (e : Env P) (i : Nat) (w w' : World (State P)) (b : Bool) :
    (settleInbound e i).run w = .ok (b, w') ↔ Settled e i w w' b := by
  unfold settleInbound Settled
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, register_ok, payAll_ok,
    modifyFam_ok_iff, pure_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, m, _, ⟨hm, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, rfl, _, _, ⟨p, l, hp, rfl⟩, _, _, rfl, hb, rfl⟩
    exact ⟨m, hm, hc, ⟨p, l, hp, rfl⟩, hb⟩
  · rintro ⟨m, hm, hc, ⟨p, l, hp, rfl⟩, hb⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, m, _, ⟨hm, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, rfl, (), _, ⟨p, l, hp, rfl⟩, (), _, rfl, hb, rfl⟩

/-- SCCP effects: family tables, movements and recipient registration. No issuance or destruction. -/
def effectsOf : Effects := { fam := true, moves := true, registers := true }

theorem settleInbound_within (e : Env P) (i : Nat) : (settleInbound e i).Within effectsOf := by
  unfold settleInbound
  effects [checkAll_within, register_within effectsOf rfl, payAll_within effectsOf rfl rfl]

/-! ## A message settles at most once -/

theorem setRev_inbound (s : State P) (n r : Nat) (f : Rev → Rev) : (setRev s n r f).inbound = s.inbound := by
  unfold setRev; split; · rfl
  · split <;> rfl

theorem strand_inbound (s : State P) (n q : Nat) : (strand s n q).inbound = s.inbound := by
  unfold strand; split <;> rfl

theorem claim_inbound (s : State P) (n r f : Nat) : (claim s n r f).inbound = s.inbound := by
  unfold claim; split
  · split <;> rfl
  · rfl

/-- A decision writes exactly the record it settles; the record stays pending only when held. -/
theorem inboundAfter_record (e : Env P) (i : Nat) (m : InRec) (d : Decision) (s : State P)
    (hd : ∀ x, d ≠ .refuse x) : ∃ st, (inboundAfter e i m d s).inbound = put s.inbound i (some { m with status := st }) ∧
      (st.isPending = true ↔ ∃ r new, d = .hold r new) := by
  cases d with
  | refuse x => exact absurd rfl (hd x)
  | hold x new => exact ⟨.pending x, rfl, by simp [InStatus.isPending]⟩
  | zero => exact ⟨.released 0, by simp only [inboundAfter, claim_inbound]; rfl, by simp [InStatus.isPending]⟩
  | release new q cs =>
    exact ⟨.released q, by simp only [inboundAfter, claim_inbound, setIn, decPending, debit, setRev_inbound],
      by simp [InStatus.isPending]⟩
  | strand q =>
    exact ⟨.stranded q, by simp only [inboundAfter, claim_inbound, setIn, decPending, debit, setRev_inbound,
      strand_inbound], by simp [InStatus.isPending]⟩
  | bounce t q =>
    exact ⟨_, by simp only [inboundAfter, claim_inbound, setIn, decPending, writeOutbound, debit, credit,
      setRev_inbound]; rfl, by simp [InStatus.isPending]⟩

/-- A settlement needs a pending record; a terminal one is never settled again. -/
theorem settled_pending {e : Env P} {i : Nat} {w w' : World (State P)} {b : Bool} (h : Settled e i w w' b) :
    ∃ m, w.fam.inbound i = some m ∧ m.status.isPending = true := by
  obtain ⟨m, hm, hc, _⟩ := h
  refine ⟨m, hm, ?_⟩
  cases hp : m.status.isPending with
  | true => rfl
  | false =>
    have : decideInbound e w.fam w.ledger i = .refuse .policy := by simp [decideInbound, hm, hp]
    rw [this] at hc
    exact absurd (hc (false, .policy) (by simp [effectChecks])) (by simp)

theorem settled_not_refused {e : Env P} {i : Nat} {w w' : World (State P)} {b : Bool}
    (h : Settled e i w w' b) : ∀ x, decideInbound e w.fam w.ledger i ≠ .refuse x := by
  intro x hx
  obtain ⟨m, hm, hc, _⟩ := h
  rw [hx] at hc
  exact absurd (hc (false, x) (by simp [effectChecks])) (by simp)

/-- The exact effect on the message table: only `i`, and it leaves `Pending` unless held. -/
theorem settled_record {e : Env P} {i : Nat} {w w' : World (State P)} {b : Bool} (h : Settled e i w w' b) :
    ∃ m st, w.fam.inbound i = some m ∧ m.status.isPending = true ∧
      w'.fam.inbound = put w.fam.inbound i (some { m with status := st }) ∧
      (st.isPending = true ↔ ∃ r new, decideInbound e w.fam w.ledger i = .hold r new) := by
  obtain ⟨m, hm, hp⟩ := settled_pending h
  have hn := settled_not_refused h
  obtain ⟨m', hm', _, ⟨p, l, _, rfl⟩, _⟩ := h
  rw [hm] at hm'; cases hm'
  obtain ⟨st, hs, hst⟩ := inboundAfter_record e i m (decideInbound e w.fam w.ledger i)
    { w.fam with pol := p } hn
  exact ⟨m, st, hm, hp, hs, hst⟩

end Iroha.Isi.Governance.Sccp

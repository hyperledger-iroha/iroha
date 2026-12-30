import Iroha.Isi.SorafsMarket.Moderation.Journal

/-! # SoraFS moderation: challenge bond custody

The bond of a challenge is funded from the challenger's global balance into the escrow account and
settled exactly once: a full refund (accepted or expired) or a refund plus a slash (rejected). Every
settlement first checks that escrow covers the sum of all unsettled bonds. -/

namespace Iroha.Isi.SorafsMarket.Moderation

def holding (d : AssetDefId) (a : AccountId) : AssetKey := ⟨a, d, .global⟩

/-- Contribution of one stored challenge to the liability of an escrow balance. -/
def owed (k : AssetKey) (_ : Key × Nat) (c : Challenge) : Nat :=
  if c.bond.settled.isNone ∧ holding c.bond.asset c.bond.escrow = k then c.bond.amount else 0

/-- `unsettled_moderation_bond_liability`. -/
def State.liability (s : State) (k : AssetKey) : Nat := Table.sum (owed k) s.challenges

/-- The scan validates every stored challenge. -/
def State.scannable (s : State) (l : Ledger) : Bool :=
  s.challenges.all (fun e => (s.challenge l e.1.1 e.1.2).isSome)

/-- `ensure_moderation_bond_custody_fully_backed`. -/
def State.backed (s : State) (l : Ledger) (k : AssetKey) : Bool :=
  s.scannable l && decide (s.liability k ≤ l.amount k)

def Challenge.escrowKey (c : Challenge) : AssetKey := holding c.bond.asset c.bond.escrow

/-- Slash of a decision. -/
def slashOf (l : Ledger) (c : Challenge) (cs : Case) (d : Decision) : Option Nat :=
  match d with
  | .rejected => (l.spec c.bond.asset).map (fun sp => slashAmount sp c.bond.amount cs.policy.slashBps)
  | _ => some 0

/-- A zero leg moves nothing. -/
def payIf (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) : Prog State Unit :=
  if q = 0 then pure () else pay K p s t q

/-- `settle_moderation_challenge_bond`: both legs. -/
def settle (K : Kernel) (c : Challenge) (cs : Case) (d : Decision) : Prog State Unit := do
  require c.bond.settled.isNone .policy
  let w ← view
  let sl ← expect (slashOf w.ledger c cs d) .notFound
  require (sl ≤ c.bond.amount) .arithmetic
  require (w.fam.backed w.ledger c.escrowKey) .policy
  payIf K (.challengeRefund c.challenger) c.escrowKey (holding c.bond.asset c.challenger)
    (c.bond.amount - sl)
  payIf K (.challengeSlash c.challenger) c.escrowKey (holding c.bond.asset c.bond.slashTo) sl

def PaidIf (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) (l l' : Ledger) : Prop :=
  if q = 0 then l' = l else Paid K p s t q l l'

/-- Both legs of one settlement. -/
def Settled (K : Kernel) (s : State) (c : Challenge) (cs : Case) (d : Decision) (l l' : Ledger) :
    Prop :=
  c.bond.settled.isNone = true ∧ ∃ sl, slashOf l c cs d = some sl ∧ sl ≤ c.bond.amount ∧
  s.backed l c.escrowKey = true ∧
  ∃ m, PaidIf K (.challengeRefund c.challenger) c.escrowKey (holding c.bond.asset c.challenger)
      (c.bond.amount - sl) l m ∧
    PaidIf K (.challengeSlash c.challenger) c.escrowKey (holding c.bond.asset c.bond.slashTo) sl m l'

theorem payIf_ok {K p s t q} {w w' : World State} {u : Unit} :
    (payIf K p s t q).run w = .ok (u, w') ↔
      ∃ l, PaidIf K p s t q w.ledger l ∧ w' = { w with ledger := l } := by
  unfold payIf PaidIf
  by_cases h : q = 0
  · simp only [h, if_true, pure_ok_iff]
    exact ⟨fun h => ⟨_, rfl, h.2⟩, fun ⟨l, hl, h⟩ => ⟨trivial, by rw [h, hl]⟩⟩
  · simpa [h] using pay_ok

theorem payIf_within {K p s t q} : (payIf K p s t q).Within Effects.transfers := by
  unfold payIf; effects [pay_within rfl]

theorem settle_ok {K c cs d} {w w' : World State} {u : Unit} :
    (settle K c cs d).run w = .ok (u, w') ↔
      ∃ l, Settled K w.fam c cs d w.ledger l ∧ w' = { w with ledger := l } := by
  isi_ok [settle, payIf_ok]
  constructor
  · rintro ⟨h1, sl, h2, h3, h4, _, ⟨m, h5, rfl⟩, l, h6, rfl⟩
    exact ⟨l, by unfold Settled; exact ⟨h1, sl, h2, h3, h4, m, h5, h6⟩, rfl⟩
  · rintro ⟨l, ⟨h1, sl, h2, h3, h4, m, h5, h6⟩, rfl⟩
    exact ⟨h1, sl, h2, h3, h4, _, ⟨m, h5, rfl⟩, l, h6, rfl⟩

theorem settle_within {K c cs d} : (settle K c cs d).Within Effects.transfers := by
  unfold settle; effects [payIf_within]

/-- The stored record after a settlement. -/
def Challenge.close (c : Challenge) (d : Decision) (a : AccountId) (now sl : Nat) : Challenge :=
  { c with
    decision := some (d, a, now)
    bond := { c.bond with refunded := c.bond.amount - sl, slashed := sl, settled := some now } }

/-- A closed challenge splits its bond exactly and is settled. -/
theorem Challenge.close_split (c : Challenge) (d a now sl) (h : sl ≤ c.bond.amount) :
    (c.close d a now sl).bond.refunded + (c.close d a now sl).bond.slashed = c.bond.amount ∧
    (c.close d a now sl).bond.settled = some now := by
  refine ⟨?_, rfl⟩
  show c.bond.amount - sl + sl = _
  omega

theorem PaidIf.debit {K p s t q l l'} (h : PaidIf K p s t q l l') (hs : K.Spares s) :
    l.amount s ≤ l'.amount s + q := by
  unfold PaidIf at h
  split at h
  · rw [h]; omega
  · exact h.debit' hs

theorem PaidIf.other {K p s t k q l l'} (h : PaidIf K p s t q l l') (hk : K.Spares k)
    (hs : s ≠ k) : l.amount k ≤ l'.amount k := by
  unfold PaidIf at h
  split at h
  · rw [h]; omega
  · exact h.other hk hs

/-- One settlement lowers escrow by at most the bond, whatever the decision, and lowers no other
balance that carries moderation liability. -/
theorem Settled.debit {K s c cs d l l'} (h : Settled K s c cs d l l') (k : AssetKey)
    (hs : K.Spares k) : l.amount k ≤ l'.amount k + if c.escrowKey = k then c.bond.amount else 0 := by
  obtain ⟨_, sl, _, hle, _, m, hr, hsl⟩ := h
  by_cases hk : c.escrowKey = k
  · subst hk
    have a1 := hr.debit hs
    have a2 := hsl.debit hs
    rw [if_pos rfl]
    omega
  · have a1 := hr.other hs hk
    have a2 := hsl.other hs hk
    rw [if_neg hk]
    omega

end Iroha.Isi.SorafsMarket.Moderation

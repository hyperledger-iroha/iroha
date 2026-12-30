import Iroha.Isi.SorafsMarket.Moderation.Bond

/-! # SoraFS moderation: raising and resolving challenges -/

namespace Iroha.Isi.SorafsMarket.Moderation

structure Raise where
  key : Key
  id : Nat
  kind : Kind
  target : Option AccountId
  evidence : Nat
  reason : Nat

def Raise.open_ (r : Raise) (b : Block) (k : Case) : Bool :=
  k.status == .open_ && decide (k.spec.commitBy < b.nowMs ∧ b.nowMs ≤ k.spec.challengeBy) &&
  k.reveals == 0 && r.target.all (fun j => k.spec.jurors.contains j)

/-- Every earlier challenge of the case is readable, by another account and on other evidence. -/
def Raise.distinct (r : Raise) (s : State) (l : Ledger) (a : AccountId) (ids : List Nat) : Bool :=
  ids.all (fun i => match s.challenge l r.key i with
    | none => false
    | some c => c.challenger != a && c.evidence != r.evidence)

/-- Custody accounts, numeric specification and split of the pinned bond. -/
def Raise.bondOk (l : Ledger) (a : AccountId) (p : Policy) : Bool :=
  a != p.escrow && a != p.slashTo && l.account p.escrow && l.account p.slashTo &&
  (match l.spec p.asset with
   | none => false
   | some sp => let sl := slashAmount sp p.bond p.slashBps
     decide (sl ≤ p.bond) && sp.admits p.bond && sp.admits sl && sp.admits (p.bond - sl))

def Raise.record (r : Raise) (b : Block) (a : AccountId) (p : Policy) : Challenge :=
  ⟨r.key, r.id, a, r.kind, r.target, r.evidence, r.reason, b.nowMs,
    ⟨p.asset, p.bond, p.escrow, p.slashTo, 0, 0, none⟩, none⟩

def Raise.case (r : Raise) (k : Case) : Case :=
  { k with challenges := k.challenges + 1, ids := insertId r.id k.ids, pending := k.pending + 1 }

def Raise.state (r : Raise) (b : Block) (a : AccountId) (s : State) (k : Case) : State :=
  { s with
    challenges := s.challenges.put (r.key, r.id) (r.record b a k.policy)
    cases := s.cases.put r.key (r.case k) }

/-- `ensure_moderation_bond_reserve_after_debit` on the debited balance: funding a bond may not be
paid out of other bonds. -/
def Raise.keeps (s : State) (l l' : Ledger) (k : AssetKey) : Bool :=
  s.scannable l && decide (s.liability k ≤ l'.amount k)

def Raise.exec (K : Kernel) (b : Block) (a : AccountId) (r : Raise) : Prog State Unit := do
  let w ← view
  require (w.fam.op.idOk r.key.1 && w.fam.op.idOk r.key.2 && w.fam.op.idOk r.id) .malformed
  require (w.ledger.account a) .notFound
  require (r.evidence != 0 && w.fam.op.reasonOk r.reason) .malformed
  require (!r.kind.targeted || r.target.isSome) .malformed
  require (b.nowMs != 0) .policy
  let k ← expect (w.fam.case r.key) .notFound
  require (r.open_ b k) .policy
  expectNone (w.fam.challenges.get (r.key, r.id)) .alreadyExists
  require (r.distinct w.fam w.ledger a k.ids) .policy
  require (k.challenges < k.policy.maxChallenges) .policy
  require (k.challenges + 1 ≤ u32Max && k.pending + 1 ≤ u32Max) .arithmetic
  require (Raise.bondOk w.ledger a k.policy) .policy
  pay K (.challengeBond a) (holding k.policy.asset a) (holding k.policy.asset k.policy.escrow)
    k.policy.bond
  let v ← view
  require (Raise.keeps w.fam w.ledger v.ledger (holding k.policy.asset a)) .policy
  let s ← expect ((r.state b a w.fam k).finish b
    (fun x => (inc x.challenges).map (fun n => { x with challenges := n })) .raised r.key a) .policy
  setFam s

theorem Raise.ok_iff (K b a r w w') : (Raise.exec K b a r).run w = .ok ((), w') ↔
    w.fam.op.idOk r.key.1 = true ∧ w.fam.op.idOk r.key.2 = true ∧ w.fam.op.idOk r.id = true ∧
    w.ledger.account a = true ∧ (r.evidence != 0) = true ∧ w.fam.op.reasonOk r.reason = true ∧
    (r.kind.targeted = false ∨ r.target.isSome = true) ∧ (b.nowMs != 0) = true ∧
    ∃ k, w.fam.case r.key = some k ∧ r.open_ b k = true ∧
    w.fam.challenges.get (r.key, r.id) = none ∧ r.distinct w.fam w.ledger a k.ids = true ∧
    k.challenges < k.policy.maxChallenges ∧ k.challenges + 1 ≤ u32Max ∧ k.pending + 1 ≤ u32Max ∧
    Raise.bondOk w.ledger a k.policy = true ∧
    ∃ l, Paid K (.challengeBond a) (holding k.policy.asset a)
      (holding k.policy.asset k.policy.escrow) k.policy.bond w.ledger l ∧
    Raise.keeps w.fam w.ledger l (holding k.policy.asset a) = true ∧
    ∃ s, (r.state b a w.fam k).finish b
      (fun x => (inc x.challenges).map (fun n => { x with challenges := n })) .raised r.key a
        = some s ∧ w' = ⟨l, w.authz, s⟩ := by
  isi_ok [Raise.exec, pay_ok]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, h7, h8, k, h9, h10, h11, h12, h13, h14, h15, h16, _,
      ⟨l, h17, rfl⟩, h19, s, h18, rfl⟩
    exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, k, h9, h10, h11, h12, h13, h14, h15, h16, l, h17, h19, s,
      h18, rfl⟩
  · rintro ⟨h1, h2, h3, h4, h5, h6, h7, h8, k, h9, h10, h11, h12, h13, h14, h15, h16, l, h17, h19,
      s, h18, rfl⟩
    exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, k, h9, h10, h11, h12, h13, h14, h15, h16, _,
      ⟨l, h17, rfl⟩, h19, s, h18, rfl⟩

theorem Raise.within (K b a r) : (Raise.exec K b a r).Within Effects.transfers := by
  unfold Raise.exec; effects [pay_within rfl]

theorem Raise.conserves {K b a r w w'} (h : (Raise.exec K b a r).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Raise.within K b a r).supply_eq rfl rfl rfl h

/-- Any registered account that is not a custody account may challenge, with its own bond. -/
theorem Raise.authority {K b a r w w'} (h : (Raise.exec K b a r).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ ∃ k, w.fam.case r.key = some k ∧ a ≠ k.policy.escrow ∧
      a ≠ k.policy.slashTo ∧ k.spec.commitBy < b.nowMs ∧ b.nowMs ≤ k.spec.challengeBy := by
  obtain ⟨_, _, _, ha, _, _, _, _, k, hk, ho, _, _, _, _, _, hb, _⟩ := (Raise.ok_iff ..).1 h
  simp only [Raise.bondOk, Bool.and_eq_true, bne_iff_ne, ne_eq] at hb
  simp only [Raise.open_, Bool.and_eq_true, decide_eq_true_eq] at ho
  exact ⟨ha, k, hk, hb.1.1.1.1, hb.1.1.1.2, ho.1.1.2.1, ho.1.1.2.2⟩

/-- A challenge identifier is raised once and starts unsettled. -/
theorem Raise.once {K b a r w w'} (h : (Raise.exec K b a r).run w = .ok ((), w')) :
    w.fam.challenges.get (r.key, r.id) = none ∧
    ∃ c, w'.fam.challenges.get (r.key, r.id) = some c ∧ c.bond.settled = none ∧ c.decision = none ∧
      c.challenger = a := by
  obtain ⟨_, _, _, _, _, _, _, _, k, _, _, hn, _, _, _, _, _, l, _, _, s, hs, rfl⟩ :=
    (Raise.ok_iff ..).1 h
  obtain ⟨x, x', e, h', _, _, _, rfl⟩ := finish_spec hs
  exact ⟨hn, r.record b a k.policy, by simp [Raise.state], rfl, rfl, rfl⟩

/-! ## Resolution -/

structure Resolve where
  key : Key
  id : Nat
  decision : Decision

def Resolve.case (r : Resolve) (k : Case) (n m : Nat) : Case :=
  if r.decision = .accepted then { k with pending := n, accepted := m, status := .challenged }
  else { k with pending := n }

/-- The accepted counter after the decision. -/
def Resolve.count (r : Resolve) (k : Case) : Option Nat :=
  if r.decision = .accepted then addMax u32Max k.accepted 1 else some k.accepted

def Resolve.open_ (b : Block) (p : Appeal) (k : Case) : Bool :=
  p.status == .open_ && k.status != .finalized && decide (b.nowMs ≤ k.spec.resolveBy) &&
  k.reveals == 0

def Resolve.state (r : Resolve) (b : Block) (a : AccountId) (s : State) (k : Case) (c : Challenge)
    (sl n m : Nat) : State :=
  { s with
    challenges := s.challenges.put (r.key, r.id) (c.close r.decision a b.nowMs sl)
    cases := s.cases.put r.key (r.case k n m) }

def Resolve.exec (K : Kernel) (b : Block) (a : AccountId) (r : Resolve) : Prog State Unit := do
  let w ← view
  require (mayManage b w.authz a) .unauthorized
  require (w.fam.op.idOk r.key.1 && w.fam.op.idOk r.key.2 && w.fam.op.idOk r.id) .malformed
  require (r.decision != .expired) .malformed
  require (b.nowMs != 0) .policy
  let p ← expect (w.fam.appeal r.key) .notFound
  let k ← expect (w.fam.case r.key) .notFound
  require (Resolve.open_ b p k) .policy
  let c ← expect (w.fam.challenge w.ledger r.key r.id) .notFound
  require c.decision.isNone .policy
  let n ← expect (subNat k.pending 1) .arithmetic
  let m ← expect (r.count k) .arithmetic
  settle K c k r.decision
  let sl ← expect (slashOf w.ledger c k r.decision) .notFound
  let s ← expect ((r.state b a w.fam k c sl n m).finish b some .resolved r.key a) .policy
  setFam s

theorem Resolve.ok_iff (K b a r w w') : (Resolve.exec K b a r).run w = .ok ((), w') ↔
    mayManage b w.authz a = true ∧ w.fam.op.idOk r.key.1 = true ∧ w.fam.op.idOk r.key.2 = true ∧
    w.fam.op.idOk r.id = true ∧ (r.decision != .expired) = true ∧ (b.nowMs != 0) = true ∧
    ∃ p, w.fam.appeal r.key = some p ∧
    ∃ k, w.fam.case r.key = some k ∧ Resolve.open_ b p k = true ∧
    ∃ c, w.fam.challenge w.ledger r.key r.id = some c ∧ c.decision.isNone = true ∧
    ∃ n, subNat k.pending 1 = some n ∧
    ∃ m, r.count k = some m ∧
    ∃ l, Settled K w.fam c k r.decision w.ledger l ∧
    ∃ sl, slashOf w.ledger c k r.decision = some sl ∧
    ∃ s, (r.state b a w.fam k c sl n m).finish b some .resolved r.key a = some s ∧
      w' = ⟨l, w.authz, s⟩ := by
  isi_ok [Resolve.exec, settle_ok]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, p, h7, k, h8, h9, c, h10, h11, n, h12, m, h13, _,
      ⟨l, h14, rfl⟩, sl, h15, s, h16, rfl⟩
    exact ⟨h1, h2, h3, h4, h5, h6, p, h7, k, h8, h9, c, h10, h11, n, h12, m, h13, l, h14, sl, h15,
      s, h16, rfl⟩
  · rintro ⟨h1, h2, h3, h4, h5, h6, p, h7, k, h8, h9, c, h10, h11, n, h12, m, h13, l, h14, sl, h15,
      s, h16, rfl⟩
    exact ⟨h1, h2, h3, h4, h5, h6, p, h7, k, h8, h9, c, h10, h11, n, h12, m, h13, _,
      ⟨l, h14, rfl⟩, sl, h15, s, h16, rfl⟩

theorem Resolve.within (K b a r) : (Resolve.exec K b a r).Within Effects.transfers := by
  unfold Resolve.exec; effects [settle_within]

theorem Resolve.conserves {K b a r w w'} (h : (Resolve.exec K b a r).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (Resolve.within K b a r).supply_eq rfl rfl rfl h

theorem Resolve.authority {K b a r w w'} (h : (Resolve.exec K b a r).run w = .ok ((), w')) :
    b.height = 1 ∨ w.authz.holds a manages = true := by
  simpa [mayManage] using ((Resolve.ok_iff ..).1 h).1

end Iroha.Isi.SorafsMarket.Moderation

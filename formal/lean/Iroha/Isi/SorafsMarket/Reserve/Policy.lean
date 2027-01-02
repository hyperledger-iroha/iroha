import Iroha.Isi.SorafsMarket.Reserve.Journal

/-! # SoraFS reserve: policy activation and account registration -/

namespace Iroha.Isi.SorafsMarket.Reserve

def governs : Perm := unit "CanSetSorafsReservePolicy"

/-- `ensure_apr_rotation_has_no_debt`. -/
def State.aprOk (s : State) (cur next : Policy) : Bool :=
  if [Tier.a, .b, .c].any (fun t =>
      (cur.econ.tierCfg t).map (·.apr) != (next.econ.tierCfg t).map (·.apr)) then
    s.providers.all (fun e => e.2.valid e.1 && e.2.debt == some 0)
  else true

/-- The proposed policy exactly extends the active one. -/
def State.extends (b : Block) (s : State) (p : Policy) : Bool :=
  match s.head with
  | none => p.revision == 1 && p.predecessor.isNone
  | some h => decide (h.policy.at_ ≤ b.now) && decide (h.policy.policy.revision + 1 ≤ u64Max) &&
    p.revision == h.policy.policy.revision + 1 && p.predecessor == some h.policy.digest &&
    s.aprOk h.policy.policy p && p.asset == h.policy.policy.asset &&
    p.custody == h.policy.policy.custody && p.treasury == h.policy.policy.treasury

def policyEvent (b : Block) (d : Nat) (a : AccountId) : Event :=
  ⟨0, 0, 0, .policy, none, none, d, 0, none, a, b.now * 1000⟩

def SetPolicy.exec (b : Block) (a : AccountId) (p : Policy) : Prog State Unit := do
  requirePerm a governs
  require p.valid .malformed
  let w ← view
  require (w.ledger.account p.custody) .notFound
  require ([p.custody, p.treasury].all (w.fam.poolReserve · == some false)) .malformed
  require (w.ledger.account p.treasury) .notFound
  require (w.ledger.spec p.asset).isSome .notFound
  require (b.now != 0) .policy
  require w.fam.readable .malformed
  require (w.fam.extends b p) .policy
  require (b.now * 1000 ≤ u64Max) .arithmetic
  let s ← expect (w.fam.append b (policyEvent b (w.fam.digest p) a)
    (some ⟨p, w.fam.digest p, a, b.now⟩)) .policy
  setFam s

theorem SetPolicy.ok_iff (b a p w w') : (SetPolicy.exec b a p).run w = .ok ((), w') ↔
    w.authz.holds a governs = true ∧ p.valid = true ∧ w.ledger.account p.custody = true ∧
    [p.custody, p.treasury].all (w.fam.poolReserve · == some false) = true ∧
    w.ledger.account p.treasury = true ∧ (w.ledger.spec p.asset).isSome = true ∧
    (b.now != 0) = true ∧ w.fam.readable = true ∧ w.fam.extends b p = true ∧
    b.now * 1000 ≤ u64Max ∧
    ∃ s, w.fam.append b (policyEvent b (w.fam.digest p) a)
      (some ⟨p, w.fam.digest p, a, b.now⟩) = some s ∧ w' = { w with fam := s } := by
  isi_ok [SetPolicy.exec]

theorem SetPolicy.within (b a p) : (SetPolicy.exec b a p).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.authority {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    w.authz.holds a governs = true := ((SetPolicy.ok_iff ..).1 h).1

/-- Revisions strictly increase and the custody binding never changes. -/
theorem SetPolicy.revision {b a p w w' h} (hd : w.fam.head = some h)
    (hok : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    p.revision = h.policy.policy.revision + 1 ∧ p.asset = h.policy.policy.asset ∧
    p.custody = h.policy.policy.custody ∧ p.treasury = h.policy.policy.treasury := by
  obtain ⟨_, _, _, _, _, _, _, _, he, _⟩ := (SetPolicy.ok_iff ..).1 hok
  simp only [State.extends, hd, Bool.and_eq_true, beq_iff_eq] at he
  obtain ⟨⟨⟨⟨⟨⟨⟨_, _⟩, h1⟩, _⟩, _⟩, h2⟩, h3⟩, h4⟩ := he
  exact ⟨h1, h2, h3, h4⟩

/-- Neither account of an accepted policy is the reserve of a private pool, which could not pay. -/
theorem SetPolicy.unpooled {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    w.fam.poolReserve p.custody = some false ∧ w.fam.poolReserve p.treasury = some false := by
  simpa using ((SetPolicy.ok_iff ..).1 h).2.2.2.1

/-- `credit_cap`. -/
def creditCap (p : Policy) (t : Terms) : Option Nat :=
  (p.econ.quote t 0).map (fun q => match q.cap with | none => 0 | some c => min c p.maxDebt)

def fresh (t : Terms) (digest cap now : Nat) : Account :=
  ⟨t, digest, 1, 0, 0, 0, cap, .warning, 0, 0, 0, now, now, now⟩

def Register.exec (b : Block) (a : AccountId) (d : Nat) (t : Terms) : Prog State Unit := do
  let w ← view
  let p ← expect (active b w.fam d) .policy
  require (a == p.policy.ops) .unauthorized
  require (t.capacity != 0) .malformed
  require (t.owner != p.policy.custody) .policy
  let o ← expect (w.fam.owners.get t.provider) .notFound
  require (o == t.owner) .policy
  expectNone (w.fam.providers.get t.provider) .alreadyExists
  let cap ← expect (creditCap p.policy t) .arithmetic
  let s ← expect (State.emit b { w.fam with
    providers := w.fam.providers.put t.provider (fresh t p.digest cap b.now) }
    .registered t.provider none p.digest 1 a) .policy
  setFam s

theorem Register.ok_iff (b a d t w w') : (Register.exec b a d t).run w = .ok ((), w') ↔
    ∃ p, active b w.fam d = some p ∧ a = p.policy.ops ∧ (t.capacity != 0) = true ∧
    (t.owner != p.policy.custody) = true ∧
    ∃ o, w.fam.owners.get t.provider = some o ∧ o = t.owner ∧
    w.fam.providers.get t.provider = none ∧
    ∃ cap, creditCap p.policy t = some cap ∧
    ∃ s, State.emit b { w.fam with
      providers := w.fam.providers.put t.provider (fresh t p.digest cap b.now) }
      .registered t.provider none p.digest 1 a = some s ∧ w' = { w with fam := s } := by
  isi_ok [Register.exec]

theorem Register.within (b a d t) : (Register.exec b a d t).Within Effects.tables := by
  unfold Register.exec; effects

/-- The exact operations account acts, and only for the registered provider owner. -/
theorem Register.authority {b a d t w w'} (h : (Register.exec b a d t).run w = .ok ((), w')) :
    ∃ p, active b w.fam d = some p ∧ a = p.policy.ops ∧
      w.fam.owners.get t.provider = some t.owner := by
  obtain ⟨p, hp, ha, _, _, o, ho, rfl, _⟩ := (Register.ok_iff ..).1 h
  exact ⟨p, hp, ha, ho⟩

/-- A provider account cannot be registered twice. -/
theorem Register.once {b a d t w w'} (h : (Register.exec b a d t).run w = .ok ((), w')) :
    w.fam.providers.get t.provider = none ∧ ∃ c, w'.fam.providers.get t.provider = some c := by
  obtain ⟨p, _, _, _, _, o, _, _, hn, cap, _, s, hs, rfl⟩ := (Register.ok_iff ..).1 h
  exact ⟨hn, _, by rw [(emit_spec hs).1.rows.1]; exact Table.get_put_same _ _ _⟩

end Iroha.Isi.SorafsMarket.Reserve

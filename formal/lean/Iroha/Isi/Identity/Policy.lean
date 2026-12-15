import Iroha.Isi.Identity.State

/-! Identifier policies. There is no deactivation of a policy; a RAM-LFE program can be. -/

namespace Iroha.Isi.Identity
open Iroha.Isi.Nexus

/-- The policy claims the phone namespace. -/
def Policy.isPhone (p : Policy) (s : State) : Bool := p.phoneKind || p.e164 || p.program == s.phoneProgram

/-- `validate_phone_retail_policy` against the stored program. -/
def Policy.phoneOk (p : Policy) (s : State) : Bool :=
  if !p.isPhone s then p.attestor.isNone
  else p.phoneRetail && p.e164 && p.program == s.phoneProgram &&
    match p.attestor, s.programs.get p.program with
    | some k, some g => g.backend.production && g.commitmentBackend.production &&
        g.id == p.program && g.owner == p.owner && g.backend == .hkdf &&
        g.commitmentBackend == g.backend && !g.proofMode && k != g.resolver && k != g.opener &&
        (g.valid && k.mlDsa87)
    | _, _ => false

/-- `ensure_policy_authorized`. -/
def Policy.allows (p : Policy) (a b : AccountId) : Bool := a == p.owner || a == b

/-! ## Register -/

def RegisterPolicy.guards (a : AccountId) (p : Policy) (s : State) : Guards :=
  [(a == p.owner, .unauthorized), ((s.policies.get p.id).isNone, .alreadyExists), (p.phoneOk s, .policy)]

/-- `RegisterIdentifierPolicy`. -/
def RegisterPolicy.exec (a : AccountId) (p : Policy) : Prog State Unit := do
  let w ← view
  checkAll (RegisterPolicy.guards a p w.fam)
  setFam { w.fam with policies := w.fam.policies.put p.id p }

theorem RegisterPolicy.ok_iff (a : AccountId) (p : Policy) (w w' : W) :
    (RegisterPolicy.exec a p).run w = .ok ((), w') ↔ (RegisterPolicy.guards a p w.fam).hold ∧
      w' = { w with fam := { w.fam with policies := w.fam.policies.put p.id p } } := by
  isi_ok [RegisterPolicy.exec, checkAll_ok]

theorem RegisterPolicy.within (a : AccountId) (p : Policy) :
    (RegisterPolicy.exec a p).Within Effects.tables := by
  unfold RegisterPolicy.exec; effects [checkAll_within]

theorem RegisterPolicy.authority {a p} {w w' : W}
    (h : (RegisterPolicy.exec a p).run w = .ok ((), w')) : a = p.owner := by
  simpa using ((ok_iff ..).1 h).1.nth 0 rfl

theorem RegisterPolicy.fresh {a p} {w w' : W}
    (h : (RegisterPolicy.exec a p).run w = .ok ((), w')) : w.fam.policies.get p.id = none ∧
      w'.fam.policies.get p.id = some p ∧ p.phoneOk w.fam = true := by
  obtain ⟨hg, rfl⟩ := (ok_iff ..).1 h
  exact ⟨by simpa using hg.nth 1 rfl, by simp, hg.nth 2 rfl⟩

/-- A phone policy pins an attestor that is independent of the resolver and the opener of its own
owner's signed program. -/
theorem Policy.phone_pinned {p : Policy} {s : State} (hp : p.isPhone s = true)
    (h : p.phoneOk s = true) : p.phoneRetail = true ∧ p.e164 = true ∧ ∃ k g,
      p.attestor = some k ∧ s.programs.get p.program = some g ∧ g.owner = p.owner ∧
      g.backend = .hkdf ∧ g.proofMode = false ∧ k ≠ g.resolver ∧ k ≠ g.opener ∧
      k.mlDsa87 = true ∧ g.resolver.mlDsa87 = true ∧ g.opener.mlDsa87 = true := by
  unfold phoneOk at h
  simp only [hp, Bool.not_true, Bool.false_eq_true, if_false, Bool.and_eq_true] at h
  obtain ⟨⟨⟨h1, h2⟩, _⟩, h4⟩ := h
  split at h4
  · rename_i k g hk hg
    simp only [Bool.and_eq_true, beq_iff_eq, bne_iff_ne, Bool.not_eq_true'] at h4
    exact ⟨h1, h2, k, g, hk, hg, h4.1.1.1.1.1.1.2, h4.1.1.1.1.1.2, h4.1.1.1.2,
      h4.1.1.2, h4.1.2, h4.2.2, Program.admitted_keys h4.2.1⟩
  · cases h4

/-- Registration needs no permission. In particular any account that first registered the program
`phone_retail` with its own keys becomes the owner, resolver, opener and attestor of `phone#retail`. -/
theorem RegisterPolicy.permissionless (a : AccountId) (p : Policy) (g : Program) (k : AttestationKey) (w : W)
    (ho : p.owner = a) (hf : w.fam.policies.get p.id = none) (hr : p.phoneRetail = true)
    (he : p.e164 = true) (hp : p.program = w.fam.phoneProgram) (hk : p.attestor = some k)
    (hg : w.fam.programs.get p.program = some g) (hi : g.id = p.program) (hgo : g.owner = a)
    (hv : g.valid = true) (hb : g.backend = .hkdf) (h1 : k ≠ g.resolver) (h2 : k ≠ g.opener)
    (ha : k.mlDsa87 = true) :
    (RegisterPolicy.exec a p).run w =
      .ok ((), { w with fam := { w.fam with policies := w.fam.policies.put p.id p } }) := by
  have hv' := hv
  simp only [Program.valid, Program.header, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hv'
  have hc : g.commitmentBackend = .hkdf := hv'.1.1.symm.trans hb
  have hok : p.phoneOk w.fam = true := by
    unfold Policy.phoneOk
    simp [Policy.isPhone, hr, he, hp, hk, hi, hgo, ho, hv, hb, hc, h1, h2, ha, hv'.1.2, Backend.production,
      show w.fam.programs.get w.fam.phoneProgram = some g from hp ▸ hg]
  refine (ok_iff ..).2 ⟨?_, rfl⟩
  intro x hx
  simp only [guards, List.mem_cons, List.not_mem_nil, or_false] at hx
  rcases hx with rfl | rfl | rfl
  · simp [ho]
  · simp [hf]
  · exact hok

/-! ## Activate -/

/-- `ActivateIdentifierPolicy`. -/
def ActivatePolicy.exec (a : AccountId) (id : Nat) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.policies.get id) .notFound
  checkAll [(a == p.owner, .unauthorized), (!p.active, .policy), (p.phoneOk w.fam, .policy)]
  setFam { w.fam with policies := w.fam.policies.put id { p with active := true } }

theorem ActivatePolicy.ok_iff (a : AccountId) (id : Nat) (w w' : W) :
    (ActivatePolicy.exec a id).run w = .ok ((), w') ↔ ∃ p, w.fam.policies.get id = some p ∧
      Guards.hold [(a == p.owner, .unauthorized), (!p.active, .policy), (p.phoneOk w.fam, .policy)] ∧
      w' = { w with fam := { w.fam with
        policies := w.fam.policies.put id { p with active := true } } } := by
  isi_ok [ActivatePolicy.exec, checkAll_ok]

theorem ActivatePolicy.within (a : AccountId) (id : Nat) :
    (ActivatePolicy.exec a id).Within Effects.tables := by
  unfold ActivatePolicy.exec; effects [checkAll_within]

theorem ActivatePolicy.authority {a id} {w w' : W}
    (h : (ActivatePolicy.exec a id).run w = .ok ((), w')) :
    ∃ p, w.fam.policies.get id = some p ∧ p.owner = a ∧ p.active = false ∧
      w'.fam.policies.get id = some { p with active := true } := by
  obtain ⟨p, hp, hg, rfl⟩ := (ok_iff ..).1 h
  have h0 := hg.nth 0 rfl
  have h1 := hg.nth 1 rfl
  simp at h0 h1
  exact ⟨p, hp, h0.symm, h1, by simp⟩

/-- An active policy stays active under every instruction of this family that writes policies. -/
theorem ActivatePolicy.no_repeat {a id b} {w w' w'' : W}
    (h : (ActivatePolicy.exec a id).run w = .ok ((), w')) :
    (ActivatePolicy.exec b id).run w' ≠ .ok ((), w'') := by
  obtain ⟨p, _, _, _, hp'⟩ := authority h
  intro h2
  obtain ⟨q, hq, _, hf, _⟩ := authority h2
  rw [hp'] at hq; cases hq; cases hf

/-! ## Revoke -/

/-- Remove one identifier from an account's list. -/
def Account.drop (r : Account) (o : Nat) : Account := { r with opaques := r.opaques.filter (· ≠ o) }

def State.unbind (s : State) (o : Nat) (b : AccountId) (r : Account) : State :=
  { s.setAccount b (r.drop o) with opaqueUaids := s.opaqueUaids.del o, claims := s.claims.del o }

/-- `RevokeIdentifier`: the policy owner or the claimed account. -/
def Revoke.exec (a : AccountId) (policy o : Nat) : Prog State Unit := do
  let w ← view
  let c ← expect (w.fam.claims.get o) .notFound
  require (c.policy == policy) .policy
  require (match w.fam.policies.get policy with
    | some p => p.allows a c.account
    | none => a == c.account) .unauthorized
  let r ← expect (w.fam.accounts c.account) .notFound
  setFam (w.fam.unbind o c.account r)

theorem Revoke.ok_iff (a : AccountId) (policy o : Nat) (w w' : W) :
    (Revoke.exec a policy o).run w = .ok ((), w') ↔ ∃ c, w.fam.claims.get o = some c ∧
      c.policy = policy ∧ (match w.fam.policies.get policy with
        | some p => p.allows a c.account
        | none => a == c.account) = true ∧
      ∃ r, w.fam.accounts c.account = some r ∧
        w' = { w with fam := w.fam.unbind o c.account r } := by
  isi_ok [Revoke.exec]

theorem Revoke.within (a : AccountId) (policy o : Nat) :
    (Revoke.exec a policy o).Within Effects.tables := by
  unfold Revoke.exec; effects

theorem Revoke.authority {a policy o} {w w' : W}
    (h : (Revoke.exec a policy o).run w = .ok ((), w')) : ∃ c, w.fam.claims.get o = some c ∧
      (a = c.account ∨ ∃ p, w.fam.policies.get policy = some p ∧ a = p.owner) := by
  obtain ⟨c, hc, _, ha, _⟩ := (ok_iff ..).1 h
  refine ⟨c, hc, ?_⟩
  cases hp : w.fam.policies.get policy with
  | none => rw [hp] at ha; exact Or.inl (by simpa using ha)
  | some p =>
    rw [hp] at ha
    simp only [Policy.allows, Bool.or_eq_true, beq_iff_eq] at ha
    rcases ha with ha | ha
    · exact Or.inr ⟨p, rfl, ha⟩
    · exact Or.inl ha

/-- Revocation removes the claim, the index row and the account's list entry. -/
theorem Revoke.removed {a policy o} {w w' : W}
    (h : (Revoke.exec a policy o).run w = .ok ((), w')) : w'.fam.claims.get o = none ∧
      w'.fam.opaqueUaids.get o = none ∧ ∃ c r, w.fam.claims.get o = some c ∧
        w'.fam.accounts c.account = some r ∧ o ∉ r.opaques := by
  obtain ⟨c, hc, _, _, r, _, rfl⟩ := (ok_iff ..).1 h
  refine ⟨by simp [State.unbind], by simp [State.unbind], c, r.drop o, hc, ?_, ?_⟩
  · simp [State.unbind, State.setAccount]
  · simp [Account.drop]

end Iroha.Isi.Identity

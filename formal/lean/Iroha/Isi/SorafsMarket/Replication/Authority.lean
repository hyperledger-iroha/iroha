import Iroha.Isi.SorafsMarket.Replication.Types

/-! # SoraFS provider owners and provider-ingest completion authorities -/

namespace Iroha.Isi.SorafsMarket.Replication

/-- Direct owner registration is retired: governance enactment is the only path. -/
def RegisterOwner.exec (_a : AccountId) (_pid : Nat) (_owner : AccountId) : Prog State Unit :=
  fail .closed

theorem RegisterOwner.refused (a pid o w) :
    (RegisterOwner.exec a pid o).run w = .error .closed := rfl

theorem RegisterOwner.within (a pid o) : (RegisterOwner.exec a pid o).Within Effects.none :=
  Prog.Within.fail _

def UnregisterOwner.exec (_a : AccountId) (_pid : Nat) : Prog State Unit := fail .closed

theorem UnregisterOwner.refused (a pid w) :
    (UnregisterOwner.exec a pid).run w = .error .closed := rfl

theorem UnregisterOwner.within (a pid) : (UnregisterOwner.exec a pid).Within Effects.none :=
  Prog.Within.fail _

/-- `validate_provider_ingest_completion_authority_successor`. -/
def follows (cur : Option Auth) (next : Auth) : Bool :=
  next.policy.valid &&
  match cur with
  | none => next.policy.revision == 1 && next.policy.predecessor.isNone
  | some c =>
    if c = next then true
    else if c.policy.id = next.policy.id then
      decide (c.policy.revision + 1 ≤ u64Max) && next.policy.revision == c.policy.revision + 1 &&
      next.policy.predecessor == some c.policy.digest && next.policy.digest != c.policy.digest
    else next.policy.revision == 1 && next.policy.predecessor.isNone

def SetAuth.exec (a : AccountId) (pid : Nat) (expected : Option Auth) (next : Auth) :
    Prog State Unit := do
  let w ← view
  let o ← expect (w.fam.owners.get pid) .notFound
  require (o == a) .unauthorized
  require (o == next.owner) .policy
  require (w.ledger.account next.owner) .notFound
  require (w.ledger.account next.signer) .notFound
  require (w.fam.auths.get pid == some next || w.fam.auths.get pid == expected) .policy
  require (follows (w.fam.auths.get pid) next) .policy
  if w.fam.auths.get pid = some next then pure ()
  else setFam { w.fam with auths := w.fam.auths.put pid next }

def SetAuth.after (s : State) (pid : Nat) (next : Auth) : State :=
  if s.auths.get pid = some next then s else { s with auths := s.auths.put pid next }

theorem SetAuth.ok_iff (a pid ex next w w') : (SetAuth.exec a pid ex next).run w = .ok ((), w') ↔
    ∃ o, w.fam.owners.get pid = some o ∧ o = a ∧ o = next.owner ∧
    w.ledger.account next.owner = true ∧ w.ledger.account next.signer = true ∧
    (w.fam.auths.get pid = some next ∨ w.fam.auths.get pid = ex) ∧
    follows (w.fam.auths.get pid) next = true ∧
    w' = { w with fam := SetAuth.after w.fam pid next } := by
  by_cases h : w.fam.auths.get pid = some next
  · isi_ok [SetAuth.exec, SetAuth.after, h, if_true]
  · isi_ok [SetAuth.exec, SetAuth.after, h, if_false]

theorem SetAuth.within (a pid ex next) : (SetAuth.exec a pid ex next).Within Effects.tables := by
  unfold SetAuth.exec; effects

/-- Only the exact governed owner installs an authority, and only bound to itself. -/
theorem SetAuth.authority {a pid ex next w w'}
    (h : (SetAuth.exec a pid ex next).run w = .ok ((), w')) :
    w.fam.owners.get pid = some a ∧ next.owner = a := by
  obtain ⟨o, ho, rfl, hn, _⟩ := (SetAuth.ok_iff ..).1 h
  exact ⟨ho, hn.symm⟩

/-- Within one signer-policy identity the revision strictly increases and binds its predecessor. -/
theorem SetAuth.monotone {a pid ex next w w' c}
    (h : (SetAuth.exec a pid ex next).run w = .ok ((), w')) (hc : w.fam.auths.get pid = some c)
    (hne : c ≠ next) (hid : c.policy.id = next.policy.id) :
    next.policy.revision = c.policy.revision + 1 ∧ next.policy.predecessor = some c.policy.digest := by
  obtain ⟨_, _, _, _, _, _, _, hf, _⟩ := (SetAuth.ok_iff ..).1 h
  simp only [follows, hc, hne, hid, if_true, if_false, Bool.and_eq_true, beq_iff_eq] at hf
  exact ⟨hf.2.1.1.2, hf.2.1.2⟩

/-! ## Revocation -/

/-- `ensure_provider_not_needed_by_pending_replication`. -/
def State.notNeeded (s : State) (pid : Nat) : Bool :=
  s.orders.all (fun e => e.2.status != .pending || (e.2.valid s.syntaxOk &&
    !(e.2.order.assigns.any (·.provider == pid) && !e.2.done.any (·.provider == pid))))

def Revoke.exec (a : AccountId) (pid : Nat) (expected : Auth) : Prog State Unit := do
  require expected.policy.valid .malformed
  let w ← view
  let o ← expect (w.fam.owners.get pid) .notFound
  require (o == a && expected.owner == o) .unauthorized
  require (w.fam.auths.get pid == some expected) .policy
  require (w.fam.notNeeded pid) .policy
  setFam { w.fam with auths := w.fam.auths.del pid }

theorem Revoke.ok_iff (a pid ex w w') : (Revoke.exec a pid ex).run w = .ok ((), w') ↔
    ex.policy.valid = true ∧
    ∃ o, w.fam.owners.get pid = some o ∧ o = a ∧ ex.owner = o ∧
    w.fam.auths.get pid = some ex ∧ w.fam.notNeeded pid = true ∧
    w' = { w with fam := { w.fam with auths := w.fam.auths.del pid } } := by
  isi_ok [Revoke.exec]

theorem Revoke.within (a pid ex) : (Revoke.exec a pid ex).Within Effects.tables := by
  unfold Revoke.exec; effects

theorem Revoke.authority {a pid ex w w'} (h : (Revoke.exec a pid ex).run w = .ok ((), w')) :
    w.fam.owners.get pid = some a ∧ ex.owner = a := by
  obtain ⟨_, o, ho, rfl, hn, _⟩ := (Revoke.ok_iff ..).1 h
  exact ⟨ho, hn⟩

/-- No pending order still waits for a completion of the revoked provider. -/
theorem Revoke.no_orphan {a pid ex w w'} (h : (Revoke.exec a pid ex).run w = .ok ((), w'))
    {id r} (hr : (id, r) ∈ w.fam.orders) (hp : r.status = .pending)
    (ha : r.order.assigns.any (·.provider == pid) = true) :
    r.done.any (·.provider == pid) = true := by
  obtain ⟨_, _, _, _, _, _, hn, _⟩ := (Revoke.ok_iff ..).1 h
  have := List.all_eq_true.1 hn _ hr
  simp only [hp, ha, bne_self_eq_false, Bool.false_or, Bool.true_and, Bool.not_not,
    Bool.and_eq_true] at this
  exact this.2

/-! ## The signer-policy lineage can be restarted

`follows` compares only with the current row. After a revocation, or after a detour through another
policy identity, revision one of an already superseded signer policy is accepted again, so the
"exact predecessor-bound monotonic successor" rule does not survive removal of the row. -/

def key1 : Auth := ⟨⟨1⟩, ⟨2⟩, ⟨7, 1, none, 10⟩⟩
def key2 : Auth := ⟨⟨1⟩, ⟨3⟩, ⟨7, 2, some 10, 11⟩⟩

def start : World State where
  ledger := { spec := fun _ => none, bal := fun _ => none, supply := fun _ => 0,
              account := fun _ => true }
  authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
  fam := { syntaxOk := fun _ => true, isAuto := fun _ => false, autoId := id,
           autoSlice := fun _ => none, owners := [(5, ⟨1⟩)], auths := [], pins := [], orders := [],
           archives := [], byOrder := [], musubi := 0 }

def at1 : World State := { start with fam := { start.fam with auths := [(5, key1)] } }
def at2 : World State := { start with fam := { start.fam with auths := [(5, key2)] } }

/-- Installing revision one, rotating to revision two, revoking, and installing revision one again
all succeed: the rotated-out signer account is active again. -/
theorem SetAuth.rollback_counterexample :
    (SetAuth.exec ⟨1⟩ 5 none key1).run start = .ok ((), at1) ∧
    (SetAuth.exec ⟨1⟩ 5 (some key1) key2).run at1 = .ok ((), at2) ∧
    (Revoke.exec ⟨1⟩ 5 key2).run at2 = .ok ((), start) ∧
    (SetAuth.exec ⟨1⟩ 5 none key1).run start = .ok ((), at1) := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · exact (SetAuth.ok_iff ..).2 ⟨⟨1⟩, rfl, rfl, rfl, rfl, rfl, Or.inr rfl, by decide +kernel, rfl⟩
  · exact (SetAuth.ok_iff ..).2 ⟨⟨1⟩, rfl, rfl, rfl, rfl, rfl, Or.inr rfl, by decide +kernel, rfl⟩
  · exact (Revoke.ok_iff ..).2 ⟨by decide, ⟨1⟩, rfl, rfl, rfl, rfl, rfl, rfl⟩
  · exact (SetAuth.ok_iff ..).2 ⟨⟨1⟩, rfl, rfl, rfl, rfl, rfl, Or.inr rfl, by decide +kernel, rfl⟩

isi "iroha.instruction.v1::sorafs::RegisterProviderOwner" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RegisterProviderOwner"]
  model := RegisterOwner.exec
  refusal := [RegisterOwner.refused]
  effects := [RegisterOwner.within]

isi "iroha.instruction.v1::sorafs::UnregisterProviderOwner" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::UnregisterProviderOwner"]
  model := UnregisterOwner.exec
  refusal := [UnregisterOwner.refused]
  effects := [UnregisterOwner.within]

isi "iroha.instruction.v1::sorafs::SetProviderIngestCompletionAuthority" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::SetProviderIngestCompletionAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn validate_provider_ingest_completion_authority_successor(",
    "crates/iroha_data_model/src/sorafs/pin_registry.rs::impl ProviderIngestCompletionSignerPolicyV1 {"]
  model := SetAuth.exec
  characterization := [SetAuth.ok_iff]
  effects := [SetAuth.within]
  authority := [SetAuth.authority]
  invariant := [SetAuth.monotone]
  property := [SetAuth.rollback_counterexample]

isi "iroha.instruction.v1::sorafs::RevokeProviderIngestCompletionAuthority" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RevokeProviderIngestCompletionAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_provider_not_needed_by_pending_replication("]
  model := Revoke.exec
  characterization := [Revoke.ok_iff]
  effects := [Revoke.within]
  authority := [Revoke.authority]
  invariant := [Revoke.no_orphan]

end Iroha.Isi.SorafsMarket.Replication

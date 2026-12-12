import Iroha.Isi.Account.ContractBinding

/-! Direct ownership offers, acceptances and cancellations. The consensus events carry copies of
the resulting lifecycle and are omitted from the table state. -/
namespace Iroha.Isi.Account.Contract

def maxRev : Nat := 2^64-1

def existsOwner (l : Ledger) : Owner → Bool
  | .account a => l.account a
  | .parliament => true

def offered (b : Binding) (to : Owner) : Binding :=
  {b with lifecycle := {b.lifecycle with pending := some to, revision := b.lifecycle.revision+1}}

def accepted (b : Binding) (who : AccountId) : Binding :=
  {b with lifecycle := {b.lifecycle with
    owner := .account who
    pending := none
    delegated := false
    revision := b.lifecycle.revision+1}}

def cancelled (b : Binding) : Binding :=
  {b with lifecycle := {b.lifecycle with pending := none, revision := b.lifecycle.revision+1}}

def Offer.exec (who : AccountId) (addr rev : Nat) (to : Owner) : Prog State Unit := do
  let b ← checked addr rev
  require (b.lifecycle.owner == .account who) .unauthorized
  require (to != b.lifecycle.owner) .policy
  let w ← view
  require (existsOwner w.ledger to) .notFound
  require (b.lifecycle.revision < maxRev) .arithmetic
  setFam (write w.fam addr (offered b to))

def Accept.exec (who : AccountId) (addr rev : Nat) : Prog State Unit := do
  let b ← checked addr rev
  require (b.lifecycle.pending == some (.account who)) .unauthorized
  require (b.lifecycle.revision < maxRev) .arithmetic
  modifyFam (fun s => write s addr (accepted b who))

def Cancel.exec (who : AccountId) (addr rev : Nat) : Prog State Unit := do
  let b ← checked addr rev
  require (b.lifecycle.owner == .account who) .unauthorized
  if b.lifecycle.pending.isNone then pure () else
    require (b.lifecycle.revision < maxRev) .arithmetic
    modifyFam (fun s => write s addr (cancelled b))

theorem Offer.ok_iff (who : AccountId) (addr rev : Nat) (to : Owner) (w w' : World State) :
    (Offer.exec who addr rev to).run w = .ok ((),w') ↔ ∃ b,
    Checks w addr rev b ∧ b.lifecycle.owner = .account who ∧ to ≠ b.lifecycle.owner ∧
    existsOwner w.ledger to = true ∧ b.lifecycle.revision < maxRev ∧
    w' = {w with fam := write w.fam addr (offered b to)} := by
  isi_ok [Offer.exec, checked_ok, bne_iff_ne]

theorem Accept.ok_iff (who : AccountId) (addr rev : Nat) (w w' : World State) :
    (Accept.exec who addr rev).run w = .ok ((),w') ↔ ∃ b, Checks w addr rev b ∧
    b.lifecycle.pending = some (.account who) ∧ b.lifecycle.revision < maxRev ∧
    w' = {w with fam := write w.fam addr (accepted b who)} := by
  isi_ok [Accept.exec, checked_ok]

theorem Cancel.ok_iff (who : AccountId) (addr rev : Nat) (w w' : World State) :
    (Cancel.exec who addr rev).run w = .ok ((),w') ↔ ∃ b, Checks w addr rev b ∧
    b.lifecycle.owner = .account who ∧ ((b.lifecycle.pending = none ∧ w' = w) ∨
      (b.lifecycle.pending ≠ none ∧ b.lifecycle.revision < maxRev ∧
        w' = {w with fam := write w.fam addr (cancelled b)})) := by
  isi_ok [Cancel.exec, checked_ok, ite_ok_iff, Option.isNone_iff_eq_none]

theorem Offer.within (who : AccountId) (addr rev : Nat) (to : Owner) :
    (Offer.exec who addr rev to).Within Effects.tables := by
  unfold Offer.exec
  effects [checked_within]

theorem Accept.within (who : AccountId) (addr rev : Nat) :
    (Accept.exec who addr rev).Within Effects.tables := by
  unfold Accept.exec
  effects [checked_within]

theorem Cancel.within (who : AccountId) (addr rev : Nat) :
    (Cancel.exec who addr rev).Within Effects.tables := by
  unfold Cancel.exec
  effects [checked_within]

theorem Offer.authority (h : (Offer.exec who addr rev to).run w = .ok ((),w')) :
    ∃ b, w.fam.bindings addr = some b ∧ b.lifecycle.owner = .account who := by
  obtain ⟨b, hb, ho, _⟩ := (ok_iff ..).1 h
  exact ⟨b,hb.1,ho⟩

theorem Cancel.authority (h : (Cancel.exec who addr rev).run w = .ok ((),w')) :
    ∃ b, w.fam.bindings addr = some b ∧ b.lifecycle.owner = .account who := by
  obtain ⟨b, hb, ho, _⟩ := (ok_iff ..).1 h
  exact ⟨b,hb.1,ho⟩

theorem Accept.authority (h : (Accept.exec who addr rev).run w = .ok ((),w')) :
    ∃ b, w.fam.bindings addr = some b ∧ b.lifecycle.pending = some (.account who) := by
  obtain ⟨b, hb, ho, _⟩ := (ok_iff ..).1 h
  exact ⟨b,hb.1,ho⟩

/-- No signer, even with a fresh expected revision, may accept without another offer. -/
theorem Accept.consumed (h : (Accept.exec who addr rev).run w = .ok ((),w')) :
    ∀ who' rev' z, (Accept.exec who' addr rev').run w' ≠ .ok ((),z) := by
  obtain ⟨b, _, _, _, rfl⟩ := (ok_iff ..).1 h
  intro other next z hnext
  obtain ⟨b', he, hp⟩ := authority hnext
  simp [write] at he
  subst b'
  cases hp

inductive Step : World State → World State → Prop where
  | offer (h : (Offer.exec who addr rev to).run w = .ok ((),w')) : Step w w'
  | accept (h : (Accept.exec who addr rev).run w = .ok ((),w')) : Step w w'
  | cancel (h : (Cancel.exec who addr rev).run w = .ok ((),w')) : Step w w'

inductive Reachable : World State → World State → Prop where
  | refl : Reachable w w
  | next : Reachable w m → Step m z → Reachable w z

def revisionAt (w : World State) (k : Nat) :=
  ((w.fam.bindings k).map (·.lifecycle.revision)).getD 0

theorem Step.monotone (h : Step w z) (k : Nat) : revisionAt w k ≤ revisionAt z k := by
  cases h with
  | offer h =>
    obtain ⟨b, hb, _, _, _, _, rfl⟩ := (Offer.ok_iff ..).1 h
    simp only [revisionAt, write]
    split <;> simp_all [offered, Checks]
  | accept h =>
    obtain ⟨b, hb, _, _, rfl⟩ := (Accept.ok_iff ..).1 h
    simp only [revisionAt, write]
    split <;> simp_all [accepted, Checks]
  | cancel h =>
    obtain ⟨b, hb, _, ⟨_, rfl⟩ | ⟨_, _, rfl⟩⟩ := (Cancel.ok_iff ..).1 h
    · exact Nat.le_refl _
    · simp only [revisionAt, write]
      split <;> simp_all [cancelled, Checks]

theorem Reachable.monotone (h : Reachable w z) (k : Nat) : revisionAt w k ≤ revisionAt z k := by
  induction h with
  | refl => exact Nat.le_refl _
  | next _ step ih => exact Nat.le_trans ih (step.monotone k)

/-- Even intervening ownership operations cannot make an accepted offer's revision usable again. -/
theorem Accept.at_most_once (h : (Accept.exec who addr rev).run w = .ok ((),m))
    (history : Reachable m z) (other : AccountId) (z' : World State) :
    (Accept.exec other addr rev).run z ≠ .ok ((),z') := by
  obtain ⟨b, hb, _, _, rfl⟩ := (ok_iff ..).1 h
  intro h'
  obtain ⟨c, hc, _⟩ := (ok_iff ..).1 h'
  have hm := history.monotone addr
  simp [revisionAt, write, accepted, hc.1, hc.2.2.2.2.2, hb.2.2.2.2.2] at hm
  omega

isi "iroha.instruction.v1::smart_contract_code::OfferContractOwnership" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::OfferContractOwnership",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn next_contract_lifecycle_revision(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn validate_for(&self, address: &ContractAddress)",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn validate(&self) -> Result<(), &'static str>",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_direct_contract_owner("]
  model := Offer.exec
  characterization := [Offer.ok_iff]
  effects := [Offer.within]
  authority := [Offer.authority]

isi "iroha.instruction.v1::smart_contract_code::AcceptContractOwnership" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::AcceptContractOwnership",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn next_contract_lifecycle_revision(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn validate_for(&self, address: &ContractAddress)",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn validate(&self) -> Result<(), &'static str>"]
  model := Accept.exec
  characterization := [Accept.ok_iff]
  effects := [Accept.within]
  authority := [Accept.authority]
  invariant := [Accept.consumed, Accept.at_most_once]

isi "iroha.instruction.v1::smart_contract_code::CancelContractOwnershipOffer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for scode::CancelContractOwnershipOffer",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn checked_contract_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn next_contract_lifecycle_revision(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn validate_for(&self, address: &ContractAddress)",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn validate(&self) -> Result<(), &'static str>",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_direct_contract_owner("]
  model := Cancel.exec
  characterization := [Cancel.ok_iff]
  effects := [Cancel.within]
  authority := [Cancel.authority]

end Iroha.Isi.Account.Contract

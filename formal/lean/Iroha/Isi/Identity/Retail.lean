import Iroha.Isi.Nexus.Base

/-! `BindRetailIdentityV1`: the pinned issuer binds one account of a retail definition to an opaque
identity, once. The model describes completed policy and activation reads under the exact
definition and data space keys. Only native activation writes these rows. A local decoder
or allocation refusal defers the attempt before it can bind an identity. Data space 0 is
`UNIVERSAL`. -/

namespace Iroha.Isi.Identity.Retail
open Iroha.Isi.Nexus

structure Policy where
  asset : AssetDefId
  dataspace : Nat
  revision : Nat
  cap : Nat
  exceptions : List Nat
  issuer : AccountId
  issuerKey : Nat
  monetaryIssuer : AccountId
  reserve : AccountId
  deriving DecidableEq

structure Activation where
  asset : AssetDefId
  dataspace : Nat
  digest : Nat
  at_ : Nat
  enforceFrom : Nat
  deriving DecidableEq

structure Attestation where
  domainOk : Bool
  asset : AssetDefId
  dataspace : Nat
  revision : Nat
  account : AccountId
  identity : Nat
  evidence : Nat
  signature : Nat
  deriving DecidableEq

structure State where
  /-- `stx.current_dataspace_id` and `stx.world.current_dataspace_id`. -/
  lane : Option Nat
  worldLane : Option Nat
  policies : AssetDefId → Nat → Option Policy
  activations : AssetDefId → Option Activation
  /-- Identity rows by definition, data space and account. -/
  identities : Table (AssetDefId × Nat × AccountId) Attestation

structure Crypto where
  digest : Policy → Nat
  verify : Nat → Attestation → Bool

abbrev W := World State

@[irreducible] def wholeUnit : Nat := 10 ^ 28
def dayMs : Nat := 86400000

/-- `validate_shape` and `validate_first_release_policy`. -/
def Policy.valid (p : Policy) : Bool :=
  p.dataspace != 0 && p.revision == 1 && p.cap != 0 && p.cap % wholeUnit == 0 &&
    p.monetaryIssuer != p.reserve && p.exceptions.isEmpty

/-- `policy_for_exact_with` checks the decoded policy under its own key. -/
def State.policy (s : State) (d : AssetDefId) (ds : Nat) : Option Policy :=
  (s.policies d ds).filter (fun p => p.asset == d && p.dataspace == ds && p.valid)

/-- `validate_activation`. -/
def Activation.valid (C : Crypto) (p : Policy) (a : Activation) : Bool :=
  decide ((a.at_ / dayMs + 1) * dayMs ≤ u64Max) &&
    a == ⟨p.asset, p.dataspace, C.digest p, a.at_, (a.at_ / dayMs + 1) * dayMs⟩

def Attestation.key (t : Attestation) : AssetDefId × Nat × AccountId := (t.asset, t.dataspace, t.account)

/-- `RetailIdentityAttestationV1::verify_for`. -/
def Attestation.verifies (C : Crypto) (t : Attestation) (p : Policy) : Bool :=
  t.domainOk && t.asset == p.asset && t.dataspace == p.dataspace && t.revision == p.revision &&
    t.identity != 0 && t.evidence != 0 && C.verify p.issuerKey t

def Bind.guards (C : Crypto) (a : AccountId) (t : Attestation) (p : Policy) (w : W) : Guards :=
  [((w.fam.activations p.asset).any (·.valid C p), .policy), (p.issuer == a, .unauthorized),
   (t.account != p.reserve, .policy), (w.ledger.account t.account, .notFound),
   (t.verifies C p, .verification), ((w.fam.identities.get t.key).isNone, .alreadyExists)]

def Bind.after (t : Attestation) (s : State) : State :=
  { s with identities := s.identities.put t.key t }

def Bind.exec (C : Crypto) (a : AccountId) (t : Attestation) : Prog State Unit := do
  let w ← view
  require (w.fam.lane == some t.dataspace && w.fam.worldLane == some t.dataspace) .policy
  let p ← expect (w.fam.policy t.asset t.dataspace) .notFound
  checkAll (Bind.guards C a t p w)
  setFam (Bind.after t w.fam)

theorem Bind.ok_iff (C : Crypto) (a : AccountId) (t : Attestation) (w w' : W) :
    (Bind.exec C a t).run w = .ok ((), w') ↔ w.fam.lane = some t.dataspace ∧
      w.fam.worldLane = some t.dataspace ∧ ∃ p, w.fam.policy t.asset t.dataspace = some p ∧
      (Bind.guards C a t p w).hold ∧ w' = { w with fam := Bind.after t w.fam } := by
  isi_ok [Bind.exec, checkAll_ok]

theorem Bind.within (C : Crypto) (a : AccountId) (t : Attestation) :
    (Bind.exec C a t).Within Effects.tables := by
  unfold Bind.exec; effects [checkAll_within]

/-- Only the policy's pinned issuer binds identities, and its key signed this binding. -/
theorem Bind.authority {C a t} {w w' : W} (h : (Bind.exec C a t).run w = .ok ((), w')) :
    ∃ p, w.fam.policies t.asset t.dataspace = some p ∧ p.issuer = a ∧ C.verify p.issuerKey t = true ∧
      t.account ≠ p.reserve := by
  obtain ⟨_, _, p, hp, hg, _⟩ := (ok_iff ..).1 h
  have h1 := hg.nth 1 rfl
  have h2 := hg.nth 2 rfl
  have h4 := hg.nth 4 rfl
  simp only [Attestation.verifies, Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at h1 h2 h4
  unfold State.policy at hp
  rw [Option.filter_eq_some_iff] at hp
  exact ⟨p, hp.1, h1, h4.2, h2⟩

/-- A binding is written once and never replaced by this instruction. -/
theorem Bind.immutable {C a t} {w w' : W} (h : (Bind.exec C a t).run w = .ok ((), w')) :
    w.fam.identities.get t.key = none ∧ w'.fam.identities.get t.key = some t ∧
      ∀ k v, w.fam.identities.get k = some v → w'.fam.identities.get k = some v := by
  obtain ⟨_, _, p, _, hg, rfl⟩ := (ok_iff ..).1 h
  have hn : w.fam.identities.get t.key = none := by simpa using hg.nth 5 rfl
  refine ⟨hn, by simp [after], fun k v hk => ?_⟩
  have hne : t.key ≠ k := fun e => by rw [e, hk] at hn; cases hn
  simp [after, hne, hk]

theorem Bind.no_replay {C a b t u} {w w' w'' : W} (h : (Bind.exec C a t).run w = .ok ((), w'))
    (hk : u.key = t.key) : (Bind.exec C b u).run w' ≠ .ok ((), w'') := by
  intro h2
  have h1 := (immutable h).2.1
  have h3 := (immutable h2).1
  rw [hk, h1] at h3
  cases h3

/-- The rest of the node keeps identity rows (account rekey and removal are other families). -/
inductive Step (C : Crypto) (w w' : W) : Prop
  | bind (a t) (h : (Bind.exec C a t).run w = .ok ((), w'))
  | env (h : w'.fam.identities = w.fam.identities)

inductive Reachable (C : Crypto) (start : W) : W → Prop
  | start : Reachable C start start
  | step {w w'} : Reachable C start w → Step C w w' → Reachable C start w'

/-- Every identity binding ever made is still there, unchanged. -/
theorem Reachable.permanent {C : Crypto} {s w : W} (h : Reachable C s w) :
    ∀ k v, s.fam.identities.get k = some v → w.fam.identities.get k = some v := by
  induction h with
  | start => exact fun _ _ h => h
  | step _ hs ih =>
    intro k v hk
    cases hs with
    | bind a t h => exact (Bind.immutable h).2.2 k v (ih k v hk)
    | env h => rw [h]; exact ih k v hk

isi "iroha.asset.retail_day.identity.bind.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/retail_daily_limit.rs::impl Execute for BindRetailIdentityV1",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn policy_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_for_exact_with<",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn retail_state_lookup_v1(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn policy_digest(",
    "crates/iroha_core/src/state/canonical_text_digest.rs::impl<K, V: Clone> Recent<K, V> {",
    "crates/iroha_core/src/state/canonical_text_digest.rs::pub(super) fn retail_activation_lookup(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::fn activation_for_exact_attempt(",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn verify_for("]
  model := Bind.exec
  characterization := [Bind.ok_iff]
  effects := [Bind.within]
  authority := [Bind.authority]
  invariant := [Bind.immutable, Bind.no_replay]

end Iroha.Isi.Identity.Retail

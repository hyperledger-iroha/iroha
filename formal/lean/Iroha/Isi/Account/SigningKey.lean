import Iroha.Core.Catalog

/-! Off-chain signing-key installation, rotation and revocation. Keys are indexed by their
canonical single-key account identity. Controller members are the public keys embedded in an
account ID (one for a single-key controller). This instruction emits no state events. -/
namespace Iroha.Isi.Account.SigningKey

abbrev Key := AccountId

structure Record where
  generation : Nat
  key : Option Key
  deriving DecidableEq

structure Reservation where
  account : AccountId
  generation : Nat
  active : Bool
  deriving DecidableEq

structure State where
  records : AccountId → Option Record
  reservations : Key → Option Reservation
  controllerMembers : AccountId → List Key

def put [DecidableEq α] (f : α → β) (x : α) (v : β) (y : α) := if y = x then v else f y

def previous (s : State) (a : AccountId) := (s.records a).bind Record.key
def generation (s : State) (a : AccountId) := ((s.records a).map Record.generation).getD 0

def retire (s : State) (k : Key) : State :=
  {s with reservations := put s.reservations k ((s.reservations k).map ({· with active := false}))}

/-- Retiring a missing reservation is an error, even when the old signing record exists. -/
def availableOld (s : State) (a : AccountId) : Bool :=
  (previous s a).all (fun k => (s.reservations k).isSome)

def after (s : State) (a : AccountId) (newKey : Option Key) : State :=
  let retired := (previous s a).elim s (retire s)
  let next := generation s a + 1
  let reserves := newKey.elim retired.reservations
    (fun k => put retired.reservations k (some ⟨a,next,true⟩))
  {retired with records := put s.records a (some ⟨next,newKey⟩), reservations := reserves}

def authorize (who a : AccountId) : Prog State Unit := do
  require (who == a) .unauthorized
  let w ← view
  require (w.ledger.account a) .notFound
  require (generation w.fam a < 2^64-1) .arithmetic

def Install.exec (who a : AccountId) (k : Key) : Prog State Unit := do
  authorize who a
  let w ← view
  require (!(w.fam.controllerMembers a).contains k) .policy
  expectNone (w.fam.reservations k) .alreadyExists
  require (!(w.ledger.account k)) .policy
  require (availableOld w.fam a) .policy
  setFam (after w.fam a (some k))

def Revoke.exec (who a : AccountId) : Prog State Unit := do
  authorize who a
  let w ← view
  let k ← expect (previous w.fam a) .notFound
  require (w.fam.reservations k).isSome .policy
  setFam (after w.fam a none)

theorem Install.ok_iff (who a : AccountId) (k : Key) (w w' : World State) :
    (Install.exec who a k).run w = .ok ((),w') ↔ who = a ∧ w.ledger.account a = true ∧
    generation w.fam a < 2^64-1 ∧ (w.fam.controllerMembers a).contains k = false ∧
    w.fam.reservations k = none ∧ w.ledger.account k = false ∧ availableOld w.fam a = true ∧
    w' = {w with fam := after w.fam a (some k)} := by
  isi_ok [Install.exec, authorize]

theorem Revoke.ok_iff (who a : AccountId) (w w' : World State) :
    (Revoke.exec who a).run w = .ok ((),w') ↔ who = a ∧ w.ledger.account a = true ∧
    generation w.fam a < 2^64-1 ∧ ∃ k, previous w.fam a = some k ∧
    (w.fam.reservations k).isSome = true ∧ w' = {w with fam := after w.fam a none} := by
  isi_ok [Revoke.exec, authorize]

theorem Install.within (who a : AccountId) (k : Key) : (Install.exec who a k).Within Effects.tables := by
  unfold Install.exec authorize
  effects

theorem Revoke.within (who a : AccountId) : (Revoke.exec who a).Within Effects.tables := by
  unfold Revoke.exec authorize
  effects

theorem Install.authority (h : (Install.exec who a k).run w = .ok ((),w')) : who = a :=
  ((ok_iff ..).1 h).1

theorem Revoke.authority (h : (Revoke.exec who a).run w = .ok ((),w')) : who = a :=
  ((ok_iff ..).1 h).1

theorem after_record (s : State) (a : AccountId) (k : Option Key) :
    (after s a k).records a = some ⟨generation s a + 1,k⟩ := by
  simp [after,put]

theorem after_reserves {s : State} {a : AccountId} {k : Option Key} {old : Key}
    (h : (s.reservations old).isSome = true) : ((after s a k).reservations old).isSome = true := by
  cases hk : previous s a <;> cases k <;> simp [after,hk,retire,put] <;> (repeat' split) <;> simp_all

theorem Install.fresh (h : (Install.exec who a k).run w = .ok ((),w')) :
    w.fam.reservations k = none ∧
    w'.fam.reservations k = some ⟨a,generation w.fam a+1,true⟩ := by
  obtain ⟨_, _, _, _, hnone, _, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨hnone, by simp [after,put]⟩

inductive Step : World State → World State → Prop where
  | install (h : (Install.exec who a k).run w = .ok ((),w')) : Step w w'
  | revoke (h : (Revoke.exec who a).run w = .ok ((),w')) : Step w w'

inductive Reachable : World State → World State → Prop where
  | refl : Reachable w w
  | next : Reachable w m → Step m z → Reachable w z

theorem Step.preserves (h : Step w z) (reserved : (w.fam.reservations k).isSome = true) :
    (z.fam.reservations k).isSome = true := by
  cases h with
  | install h =>
    obtain ⟨_, _, _, _, _, _, _, rfl⟩ := (Install.ok_iff ..).1 h
    exact after_reserves reserved
  | revoke h =>
    obtain ⟨_, _, _, _, _, _, rfl⟩ := (Revoke.ok_iff ..).1 h
    exact after_reserves reserved

theorem Reachable.preserves (h : Reachable w z) (reserved : (w.fam.reservations k).isSome = true) :
    (z.fam.reservations k).isSome = true := by
  induction h with
  | refl => exact reserved
  | next _ step ih => exact step.preserves ih

/-- A used public key stays unavailable to every future account, across rotations and revocations. -/
theorem Install.no_reuse (h : (Install.exec who a k).run w = .ok ((),m))
    (history : Reachable m z) (other target : AccountId) (z' : World State) :
    (Install.exec other target k).run z ≠ .ok ((),z') := by
  intro h'
  have hr := history.preserves (k := k) (by simp [(fresh h).2])
  simp [(fresh h').1] at hr

isi "iroha.account.signing_key.set.v1" / "Some" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::impl Execute for SetAccountSigningKeyV1",
    "crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::fn controller_contains(",
    "crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::fn reservation_key(",
    "crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::fn retire("]
  model := Install.exec
  characterization := [Install.ok_iff]
  effects := [Install.within]
  authority := [Install.authority]
  invariant := [Install.fresh, Install.no_reuse]

isi "iroha.account.signing_key.set.v1" / "None" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::impl Execute for SetAccountSigningKeyV1",
    "crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::fn reservation_key(",
    "crates/iroha_core/src/smartcontracts/isi/account_signing_key/execute.rs::fn retire("]
  model := Revoke.exec
  characterization := [Revoke.ok_iff]
  effects := [Revoke.within]
  authority := [Revoke.authority]

end Iroha.Isi.Account.SigningKey

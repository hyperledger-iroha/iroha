import Iroha.Isi.Asset.UidPolicy

/-! Mandatory enrollment reconciles every retained escrow, then every positive
balance in the ordered definition index. Revoked institutional categories are retained. From
activation on, every account that a due slash debits or credits stays enabled. -/

namespace Iroha.Isi.Asset.Uid

namespace SetSystem

def after (s : State) (v : Institution) : State := { s with
  systems := put s.systems (v.definition, v.account) (.stored v) }

/-- `ensure_staking_custody_stays_enabled`, which runs only for a row that disables its account. -/
def staysEnabled (s : State) (v : Institution) : Except Err Unit := do
  if v.enabled then return
  if (← enrollment s v.definition).isSome then
    ensure (!(s.staking.accounts v.definition).contains v.account)

theorem staysEnabled_ok {s : State} {v : Institution} : staysEnabled s v = .ok () ↔
    v.enabled = true ∨ enrollment s v.definition = .ok none ∨
      ∃ e, enrollment s v.definition = .ok (some e) ∧ v.account ∉ s.staking.accounts v.definition := by
  unfold staysEnabled
  cases v.enabled <;> rcases he : enrollment s v.definition with e | _ | e <;>
    simp [ensure, bind, Except.bind, pure, Except.pure]

def exec (a : AccountId) (v : Institution) : Prog State Unit := do
  checkOwner v.definition a
  let w ← view
  require (w.ledger.account v.account) .notFound
  let b ← liftCheck (binding w.fam v.definition v.account)
  expectNone b .policy
  let f ← liftCheck (institution w.fam.institutions v.definition v.account)
  expectNone f .policy
  require (!w.fam.escrows.any (fun e => e.custody == v.account)) .policy
  let old ← liftCheck (institution w.fam.systems v.definition v.account)
  require (nextRevision (old.map Institution.revision) v.revision) .policy
  liftCheck (staysEnabled w.fam v)
  require (w.fam.encSystem v) .malformed
  setFam (after w.fam v)

theorem exec_ok_iff (a : AccountId) (v : Institution) (w w' : World State) :
    (exec a v).run w = .ok ((), w') ↔
    (w.ledger.spec v.definition).isSome ∧ w.fam.owner v.definition = a ∧ w.fam.global v.definition ∧
    w.ledger.account v.account ∧ binding w.fam v.definition v.account = .ok none ∧
    institution w.fam.institutions v.definition v.account = .ok none ∧
    w.fam.escrows.any (fun e => e.custody == v.account) = false ∧
    ∃ old, institution w.fam.systems v.definition v.account = .ok old ∧
      nextRevision (old.map Institution.revision) v.revision ∧ staysEnabled w.fam v = .ok () ∧
      w.fam.encSystem v ∧
      w' = {w with fam := after w.fam v} := by
  isi_ok [exec, checkOwner_ok, liftCheck_ok]
  grind

theorem exec_within (a : AccountId) (v : Institution) : (exec a v).Within Effects.tables := by
  unfold exec; effects [checkOwner_within, liftCheck_within]

theorem authority {a v w w'} (h : (exec a v).run w = .ok ((), w')) :
    w.fam.owner v.definition = a := ((exec_ok_iff _ _ _ _).1 h).2.1

theorem exclusive {a v w w'} (h : (exec a v).run w = .ok ((), w')) :
    binding w.fam v.definition v.account = .ok none ∧
    institution w.fam.institutions v.definition v.account = .ok none := by
  obtain ⟨_, _, _, _, b, f, _⟩ := (exec_ok_iff _ _ _ _).1 h
  exact ⟨b, f⟩

/-- While enrollment governs the currency, no staking custody account is disabled. -/
theorem custody_stays {a v w w'} (h : (exec a v).run w = .ok ((), w')) (off : v.enabled = false)
    (governed : enrollment w.fam v.definition ≠ .ok none) :
    v.account ∉ w.fam.staking.accounts v.definition := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, s, _⟩ := (exec_ok_iff _ _ _ _).1 h
  rcases staysEnabled_ok.1 s with e | e | ⟨_, _, e⟩
  · rw [off] at e; cases e
  · exact absurd e governed
  · exact e

isi "iroha.asset.uid.system.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::impl Execute for SetAssetUidSystemAccountV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::fn owner(",
    "crates/iroha_core/src/state/asset_uid.rs::fn binding_with_owner(",
    "crates/iroha_core/src/state/asset_uid.rs::fn validate_binding(",
    "crates/iroha_core/src/state/asset_fi.rs::fn fi_with_owner(",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::fn system_with_owner(",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::pub(crate) fn ensure_staking_custody_stays_enabled(",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::fn staking_custody<",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::pub fn enrollment_with_owner("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [authority]
  invariant := [exclusive, custody_stays]

end SetSystem

namespace Activate

def addEscrow (w : World State) (d : AssetDefId) (index : List Escrow) (e : Escrow) :
    Except Err (List Escrow) := do
  if e.definition != d then return index
  ensure (!index.any (fun other => other.custody == e.custody))
  ensure (← beneficial w.fam d e.custody).isNone
  if e.remaining != 0 then
    ensure (w.ledger.bal ⟨e.custody, d, .global⟩ == some e.remaining)
    ensure (← beneficial w.fam d e.seller).isSome
  return e :: index

def checkBalance (w : World State) (d : AssetDefId) (index : List Escrow) (k : AssetKey) :
    Except Err Unit := do
  let amount := w.ledger.amount k
  if amount == 0 then return
  ensure (k.scope == .global)
  if (← beneficial w.fam d k.account).isSome then return
  let some e := index.find? (fun e => e.custody == k.account) | throw .policy
  ensure (e.remaining != 0 && amount == e.remaining)
  ensure (← beneficial w.fam d e.seller).isSome

def reconcile (w : World State) (d : AssetDefId) : Except Err Unit := do
  let index ← w.fam.escrows.foldlM (addEscrow w d) []
  (w.fam.assetKeys d).forM (checkBalance w d index)

/-- Activation admits staking custody only under an enabled enrollment of any category. -/
def custodyEnrolled (s : State) (d : AssetDefId) : Except Err Unit :=
  (s.staking.accounts d).forM fun a => do ensure ((← beneficial s d a) == some true)

theorem forM_ok (l : List α) (f : α → Except Err Unit) : l.forM f = .ok () ↔ ∀ a ∈ l, f a = .ok () := by
  induction l with
  | nil => simp [pure, Except.pure]
  | cons a l ih =>
    cases h : f a <;> simp [h, bind, Except.bind]
    exact ih

theorem custodyEnrolled_ok {s : State} {d : AssetDefId} : custodyEnrolled s d = .ok () ↔
    ∀ a ∈ s.staking.accounts d, beneficial s d a = .ok (some true) := by
  rw [custodyEnrolled, forM_ok]
  refine forall_congr' fun a => forall_congr' fun _ => ?_
  rcases beneficial s d a with e | _ | b <;> simp [ensure, bind, Except.bind]

def after (s : State) (d : AssetDefId) : State := { s with
  enrollments := put s.enrollments d (.stored ⟨d, s.height⟩) }

def exec (a : AccountId) (d : AssetDefId) : Prog State Unit := do
  checkOwner d a
  let w ← view
  let old ← liftCheck (enrollment w.fam d)
  expectNone old .alreadyExists
  liftCheck (reconcile w d)
  liftCheck (custodyEnrolled w.fam d)
  require (w.fam.encEnrollment ⟨d, w.fam.height⟩) .malformed
  setFam (after w.fam d)

theorem exec_ok_iff (a : AccountId) (d : AssetDefId) (w w' : World State) :
    (exec a d).run w = .ok ((), w') ↔
      (w.ledger.spec d).isSome ∧ w.fam.owner d = a ∧ w.fam.global d ∧
      enrollment w.fam d = .ok none ∧ reconcile w d = .ok () ∧
      custodyEnrolled w.fam d = .ok () ∧
      w.fam.encEnrollment ⟨d, w.fam.height⟩ ∧ w' = {w with fam := after w.fam d} := by
  isi_ok [exec, checkOwner_ok, liftCheck_ok]
  grind

theorem exec_within (a : AccountId) (d : AssetDefId) : (exec a d).Within Effects.tables := by
  unfold exec; effects [checkOwner_within, liftCheck_within]

theorem authority {a d w w'} (h : (exec a d).run w = .ok ((), w')) :
    w.fam.owner d = a := ((exec_ok_iff _ _ _ _).1 h).2.1

theorem no_replay {a d w w'} (h : (exec a d).run w = .ok ((), w')) (b : AccountId)
    (v : World State) : (exec b d).run w' ≠ .ok ((), v) := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := (exec_ok_iff _ _ _ _).1 h
  intro again
  have hn := ((exec_ok_iff _ _ _ _).1 again).2.2.2.1
  simp [after, enrollment, put, readRow] at hn
  split at hn <;> cases hn

/-- Enrollment never starts to govern a currency whose escrow or slash sink it would block. -/
theorem custody_enrolled {a d w w'} (h : (exec a d).run w = .ok ((), w')) :
    ∀ x ∈ w.fam.staking.accounts d, beneficial w.fam d x = .ok (some true) :=
  custodyEnrolled_ok.1 ((exec_ok_iff _ _ _ _).1 h).2.2.2.2.2.1

isi "iroha.asset.uid.enrollment.activate.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::impl Execute for ActivateAssetUidEnrollmentV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::fn owner(",
    "crates/iroha_core/src/smartcontracts/isi/asset_uid_enrollment.rs::fn staking_custody<",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::pub fn validate_reconciliation(",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::pub fn beneficial_with_owner(",
    "crates/iroha_core/src/state/asset_uid.rs::pub fn member_policy(",
    "crates/iroha_core/src/state/asset_uid.rs::pub(super) fn member_policy_with_owner(",
    "crates/iroha_core/src/state/asset_uid/binding_custody.rs::pub(super) fn binding_uid_with_owner(",
    "crates/iroha_core/src/state/asset_uid.rs::pub(super) fn decode_admitted<T>(",
    "crates/iroha_data_model/src/asset/uid/policy_custody.rs::impl AllocatedAssetUidPolicyV1 {",
    "crates/iroha_data_model/src/asset/uid.rs::fn validate_uid_shape(",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::pub fn enrollment_with_owner("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [authority]
  invariant := [no_replay, custody_enrolled]

end Activate

/-- Committed changes from all four native UID configuration instructions. -/
inductive Step : World State → World State → Prop where
  | policy : (SetPolicy.exec a p).run w = .ok ((), w') → Step w w'
  | reader : (SetReader.exec a r).run w = .ok ((), w') → Step w w'
  | system : (SetSystem.exec a v).run w = .ok ((), w') → Step w w'
  | activate : (Activate.exec a d).run w = .ok ((), w') → Step w w'

inductive Reachable (start : World State) : World State → Prop where
  | initial : Reachable start start
  | next : Reachable start w → Step w v → Reachable start v

/-- A configured wallet cannot lose or change its stored native identity through any UID command. -/
theorem preserves_binding {w v k b} (s : Step w v) (hb : w.fam.bindings k = .stored b) :
    v.fam.bindings k = .stored b := by
  cases s with
  | policy h =>
    obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (SetPolicy.exec_ok_iff _ _ _ _).1 h
    simp [SetPolicy.after, hb]
  | reader h =>
    obtain ⟨_, _, _, _, _, _, _, _, _, rfl⟩ := (SetReader.exec_ok_iff _ _ _ _).1 h
    exact hb
  | system h =>
    obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (SetSystem.exec_ok_iff _ _ _ _).1 h
    exact hb
  | activate h =>
    obtain ⟨_, _, _, _, _, _, _, rfl⟩ := (Activate.exec_ok_iff _ _ _ _).1 h
    exact hb

theorem reachable_binding {w v k b} (r : Reachable w v) (hb : w.fam.bindings k = .stored b) :
    v.fam.bindings k = .stored b := by
  induction r with
  | initial => exact hb
  | next _ step ih => exact preserves_binding step ih

end Iroha.Isi.Asset.Uid

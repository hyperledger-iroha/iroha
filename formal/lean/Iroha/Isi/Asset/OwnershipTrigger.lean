import Iroha.Isi.Asset.OwnershipTriggerState

/-! Native trigger repetition arithmetic for both encodings. Tests for a protected enacted payout
precede C10 selection; absent C10 rows dispatch via the baseline id-to-kind index. -/
namespace Iroha.Isi.Asset.Repetitions

structure Edit where
  c10 : Bool
  row : Row
  count : UInt32

def proposed (s : State) (minting : Bool) (id : Nat) (q : UInt32) : Except Err Edit := do
  let (c10,row) ← select s id
  if minting then check row.mintable .arithmetic
  let n ← lookup row.repeats .arithmetic
  let count ← if minting then do
    check (n.toNat + q.toNat < 2^32) .arithmetic
    pure (n + q)
  else do
    check (q.toNat ≤ n.toNat) .arithmetic
    pure (n - q)
  if row.kind == .data && !row.active && ({row with repeats := some count} : Row).active then
    -- advance_registration_generation uses checked_add(...).expect. Normal success requires a representable generation.
    check (s.counter + 1 < 2^64) .arithmetic
  return ⟨c10,row,count⟩

/-- Repeats are growth, so the committed list must let the submitting account through. -/
def Mint.admitted (s : State) (actor : AccountId) : Bool :=
  Registry.TriggerPolicy.admitted s.registrars (s.height == 1) false actor

/-- The list is asked after the enacted-payout test and before the row is looked up. -/
def Mint.checked (s : State) (actor : AccountId) (id : Nat) (q : UInt32) : Except Err Edit := do
  check (!(pinned s id))
  check (Mint.admitted s actor) .unauthorized
  proposed s true id q

theorem Mint.checked_ok (s actor id q e) :
    Mint.checked s actor id q = .ok e ↔ Mint.admitted s actor = true ∧ proposed s true id q = .ok e := by
  cases hp : pinned s id <;> cases ha : Mint.admitted s actor <;>
    simp [Mint.checked, proposed, select, check, hp, ha, Bind.bind, Except.bind]

def Mint.native (actor : AccountId) (id : Nat) (q : UInt32) : Prog State Unit := do
  let w ← view
  let e ← readResult (Mint.checked w.fam actor id q)
  setFam (writeRow w.fam w.authz id e.c10 e.row e.count false)

theorem Mint.native_ok (actor id q w w') :
    (Mint.native actor id q).run w = .ok ((),w') ↔ Mint.admitted w.fam actor = true ∧
      ∃ e, proposed w.fam true id q = .ok e ∧
      w' = {w with fam := writeRow w.fam w.authz id e.c10 e.row e.count false} := by
  isi_ok [Mint.native, readResult_ok, Mint.checked_ok]

theorem Mint.native_within (actor id q) : (Mint.native actor id q).Within Effects.tables := by
  unfold Mint.native
  effects [readResult_within]

/-- The native handler itself has no owner check. Without a committed list it serves every account. -/
theorem Mint.native_permissionless (actor id q w e) (open_ : w.fam.registrars = .absent)
    (h : proposed w.fam true id q = .ok e) : ∃ w', (Mint.native actor id q).run w = .ok ((),w') :=
  ⟨_,(Mint.native_ok ..).2 ⟨by simp [Mint.admitted,open_,Registry.TriggerPolicy.admitted_absent],_,h,rfl⟩⟩

/-- With a committed list, after block 1, it refuses everybody who is not on it. -/
theorem Mint.native_refuses (actor id q w w') (later : w.fam.height ≠ 1)
    (installed : w.fam.registrars ≠ .absent) (other : ∀ l, w.fam.registrars = .listed l → actor ∉ l) :
    (Mint.native actor id q).run w ≠ .ok ((),w') := by
  intro h
  have hp := ((Mint.native_ok ..).1 h).1
  simp only [Mint.admitted,Registry.TriggerPolicy.admitted_iff,beq_iff_eq,later,installed,
    Bool.false_eq_true,false_or] at hp
  obtain ⟨l,hl,mem⟩ := hp
  exact other l hl mem

def Burn.after (w : World State) (id : Nat) (e : Edit) : World State :=
  {w with
    fam := writeRow w.fam w.authz id e.c10 e.row e.count (e.count == 0)
    authz := if e.count == 0 then cleanup w.authz id else w.authz}

def Burn.native (_actor : AccountId) (id : Nat) (q : UInt32) : Prog State Unit := do
  let w ← view
  let e ← readResult (proposed w.fam false id q)
  setFam (writeRow w.fam w.authz id e.c10 e.row e.count (e.count == 0))
  if e.count == 0 then setAuthz (cleanup w.authz id)

theorem Burn.native_ok (actor id q w w') :
    (Burn.native actor id q).run w = .ok ((),w') ↔
      ∃ e, proposed w.fam false id q = .ok e ∧ w' = after w id e := by
  cases hp : proposed w.fam false id q with
  | error e => simp [Burn.native, hp, readResult]
  | ok edit =>
    by_cases hz : edit.count = 0 <;> simp [Burn.native, hp, readResult, hz, after] <;> exact eq_comm

def removalEffects : Effects := {fam := true, authz := true}
theorem Burn.native_within (actor id q) : (Burn.native actor id q).Within removalEffects := by
  unfold Burn.native
  effects [readResult_within]

theorem Burn.native_permissionless (actor id q w e) (h : proposed w.fam false id q = .ok e) :
    ∃ w', (Burn.native actor id q).run w = .ok ((),w') :=
  ⟨_,(Burn.native_ok ..).2 ⟨_,h,rfl⟩⟩

def Mint.exec (actor : AccountId) (id : Nat) (q : UInt32) : Prog State Unit := do
  admit actor id
  Mint.native actor id q

def Burn.exec (actor : AccountId) (id : Nat) (q : UInt32) : Prog State Unit := do
  admit actor id
  Burn.native actor id q

theorem Mint.ok_iff (a id q w v) :
    (Mint.exec a id q).run w = .ok ((),v) ↔ Authorized w a id ∧ Mint.admitted w.fam a = true ∧
    ∃ e, proposed w.fam true id q = .ok e ∧
      v = {w with fam := writeRow w.fam w.authz id e.c10 e.row e.count false} := by
  isi_ok [Mint.exec,admit_ok,Mint.native_ok]

theorem Burn.ok_iff (a id q w v) :
    (Burn.exec a id q).run w = .ok ((),v) ↔ Authorized w a id ∧
    ∃ e, proposed w.fam false id q = .ok e ∧ v = after w id e := by
  isi_ok [Burn.exec,admit_ok,Burn.native_ok]

theorem Mint.within (a id q) : (Mint.exec a id q).Within Effects.tables := by
  unfold Mint.exec admit
  effects [Mint.native_within]

theorem Burn.within (a id q) : (Burn.exec a id q).Within removalEffects := by
  unfold Burn.exec admit
  effects [Burn.native_within]

theorem Mint.authority {a id q w v} (h : (Mint.exec a id q).run w = .ok ((),v)) :
    Authorized w a id := ((Mint.ok_iff ..).mp h).1

/-- After block 1 the submitting account must be let through by the committed list. Owning the trigger
or holding `CanModifyTrigger` does not replace it. -/
theorem Mint.listed {a id q w v} (h : (Mint.exec a id q).run w = .ok ((),v)) :
    w.fam.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l := by
  simpa [Mint.admitted,Registry.TriggerPolicy.admitted_iff] using ((Mint.ok_iff ..).mp h).2.1

theorem Burn.authority {a id q w v} (h : (Burn.exec a id q).run w = .ok ((),v)) :
    Authorized w a id := ((Burn.ok_iff ..).mp h).1

theorem Burn.depleted_revokes (actor id q w w' e)
    (h : (Burn.exec actor id q).run w = .ok ((),w')) (hp : proposed w.fam false id q = .ok e)
    (empty : e.count = 0) (a p) (assoc : associated id p) : w'.authz.holds a p = false := by
  obtain ⟨_,u,hu,rfl⟩ := (Burn.ok_iff ..).mp h
  rw [hp] at hu
  cases hu
  simp [after,empty,cleanup_no_associated _ _ _ _ assoc]

isi "iroha.mint" / "TriggerRepetitions" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for Mint<u32, Trigger>",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_trigger_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn advance_registration_generation(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn is_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn mod_repeats(",
    "crates/iroha_core/src/state/c10_trigger_runtime.rs::pub(crate) fn update_c10_trigger<R>("]
  model := Mint.exec
  characterization := [Mint.ok_iff]
  effects := [Mint.within]
  authority := [Mint.authority, Mint.listed]

isi "iroha.burn" / "TriggerRepetitions" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for Burn<u32, Trigger>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_trigger_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn advance_registration_generation(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn is_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn mod_repeats(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_c10_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions_for_ids(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn is_permission_trigger_associated_with_any(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>("]
  model := Burn.exec
  characterization := [Burn.ok_iff]
  effects := [Burn.within]
  authority := [Burn.authority]
  invariant := [Burn.depleted_revokes]

end Iroha.Isi.Asset.Repetitions

import Iroha.Isi.Privacy.Governance

/-! Ordinary protocol policy rows and the distinct Ironwood schedule. The generic wire freezes
the Exact12 protocol and limit enums. Publication of the private IVM companion parameter uses
the parameter graph owner and has additional preconditions, treated in its own module. -/

namespace Iroha.Isi.Privacy.Schedules

structure State where
  ctx : BlockCtx
  storage : StorageSelection
  rows : Protocol → Option ProtocolPolicy
  privateParameter : Option (List UInt8)
  stagedLocks : List Nat

def current (s : State) (p : Protocol) : ProtocolPolicy := (s.rows p).getD (.initial p)
def pending (s : State) (e : Nat) (v : ProtocolLimits) : Pending ProtocolLimits := ⟨s.ctx.height,e,v⟩
def successor (s : State) (p : Protocol) (e : Nat) (v : ProtocolLimits) : ProtocolPolicy :=
  {current s p with pending := some (pending s e v)}

def opens (v : ProtocolLimits) : Bool :=
  v.protocol == .ivm && match v.values with | [i,o] => decide (2 ≤ i ∧ 2 ≤ o) | _ => false

def needsCompanion (s : State) (p : Protocol) (v : ProtocolLimits) : Bool :=
  opens (current s p).current && !opens v && (s.privateParameter.isSome || !s.stagedLocks.isEmpty)

def checks (p : Protocol) (e : Nat) (v : ProtocolLimits) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let row := current s p
  [(p != .ironwood || s.storage.ironwood, .policy), (v.protocol != .ironwood || s.storage.ironwood, .policy),
   (row.protocol == p, .policy), (row.validAt s.ctx.height, .policy), (row.pending.isNone, .alreadyExists),
   (validUpdate row.current (pending s e v), .policy), ((successor s p e v).validAt s.ctx.height, .policy)]

def after (p : Protocol) (e : Nat) (v : ProtocolLimits) (w : World State) : State :=
  {w.fam with rows := putRow w.fam.rows p (some (successor w.fam p e v))}

/-- Publish the validated row on the path with no companion parameter. -/
def rowWrite (p : Protocol) (e : Nat) (v : ProtocolLimits) (a : AccountId) : Prog State Unit :=
  governedWrite State.ctx a (checks p e v) (after p e v)

theorem row_ok_iff (p : Protocol) (e : Nat) (v : ProtocolLimits) (a : AccountId) (w w' : World State) :
    (rowWrite p e v a).run w = .ok ((),w') ↔ Governed State.ctx a w ∧
    (∀ g ∈ checks p e v w, g.1 = true) ∧ w' = {w with fam := after p e v w} :=
  governedWrite_ok ..

theorem row_effect (p : Protocol) (e : Nat) (v : ProtocolLimits) (a : AccountId) :
    (rowWrite p e v a).Within Effects.tables := governedWrite_within _ _ _ _

theorem row_future (h : (rowWrite p e v a).run w = .ok ((),w')) :
    w.fam.ctx.height < e ∧ (w'.fam.rows p).map ProtocolPolicy.current = some (current w.fam p).current := by
  obtain ⟨_, hv, rfl⟩ := (row_ok_iff ..).1 h
  have ht := hv (validUpdate (current w.fam p).current (pending w.fam e v), .policy) (by simp [checks])
  simp only [validUpdate, Bool.and_eq_true, Pending.future, decide_eq_true_eq, pending] at ht
  exact ⟨ht.1.1.1.1.2.2.1, by simp [after, putRow, successor]⟩

def ironwood (a : AccountId) (e count : Nat) : Prog State Unit := rowWrite .ironwood e ⟨.ironwood,[count]⟩ a

theorem ironwood_ok (a : AccountId) (e count : Nat) (w w' : World State) :
    (ironwood a e count).run w = .ok ((),w') ↔ Governed State.ctx a w ∧
    (∀ g ∈ checks .ironwood e ⟨.ironwood,[count]⟩ w, g.1 = true) ∧
    w' = {w with fam := after .ironwood e ⟨.ironwood,[count]⟩ w} := row_ok_iff ..
theorem ironwood_effect (a : AccountId) (e count : Nat) : (ironwood a e count).Within Effects.tables :=
  row_effect _ _ _ _
theorem ironwood_authority (h : (ironwood a e n).run w = .ok ((),w')) : Governed State.ctx a w :=
  ((ironwood_ok ..).1 h).1
theorem ironwood_future (h : (ironwood a e n).run w = .ok ((),w')) :
    w.fam.ctx.height < e ∧ (w'.fam.rows .ironwood).map ProtocolPolicy.current =
      some (current w.fam .ironwood).current := row_future (p := .ironwood) h

isi "iroha.privacy.schedule_ironwood_limits_update.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SchedulePrivacyIronwoodLimitsUpdateV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn schedule_privacy_protocol_limits_v1", "crates/iroha_core/src/runtime.rs::pub(crate) fn ensure_privacy_protocol_storage_v1", "crates/iroha_core/src/runtime/ironwood.rs::pub(crate) fn enabled(selection:", "crates/iroha_data_model/src/privacy/policy.rs::impl PrivacyProtocolPolicyV1", "crates/iroha_data_model/src/privacy/policy.rs::impl PrivacyProtocolLimitsUpdateV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := ironwood
  characterization := [ironwood_ok]
  effects := [ironwood_effect]
  authority := [ironwood_authority]
  invariant := [ironwood_future]

end Iroha.Isi.Privacy.Schedules

import Iroha.Isi.Privacy.Protocol

/-! Admission for ACE and Vega fails at the compiled profile before any registry lookup or write.
The governance and budget checks can refuse earlier. Frame size is the result of canonical Norito
encoding of the instruction, including the fallible conversion to u64. -/
namespace Iroha.Isi.Privacy.PolicyClosed

inductive Family | ace | vega

def Family.protocol : Family → Protocol
  | .ace => .ace
  | .vega => .vega

structure State where
  ctx : BlockCtx
  budget : Budget
  protocols : Protocol → Option ProtocolPolicy

def checked (p : Family) (a : AccountId) (frame : Option Nat) : Prog State Unit := do
  ensureGovernance State.ctx a
  let n ← expect frame .malformed
  require (decide (n ≤ u64Max)) .malformed
  let w ← view
  require (w.fam.budget.admits n) .policy
  require (admitted (fun _ => true) w.fam.protocols p.protocol w.fam.ctx.height) .closed

def reason (a : AccountId) (n : Option Nat) (w : World State) : Err :=
  if !(w.fam.ctx.initialGenesis || w.authz.holds a canEnactGovernance) then .unauthorized
  else match n with
    | none => .malformed
    | some k => if k > u64Max then .malformed else if w.fam.budget.admits k then .closed else .policy

theorem checked_refusal (p : Family) (a : AccountId) (n : Option Nat) (w : World State) :
    (checked p a n).run w = .error (reason a n w) := by
  cases n with
  | none =>
    cases hg : w.fam.ctx.initialGenesis <;> cases hp : w.authz.holds a canEnactGovernance <;>
      simp [checked, reason, ensureGovernance, hg, hp]
  | some n =>
    cases p <;> cases hg : w.fam.ctx.initialGenesis <;> cases hp : w.authz.holds a canEnactGovernance <;>
      by_cases h : n ≤ u64Max <;> cases hb : w.fam.budget.admits n <;>
      simp [checked, reason, ensureGovernance, Family.protocol, admitted, hg, hp, hb, h, Nat.not_lt_of_ge]

theorem checked_within (p : Family) (a : AccountId) (n : Option Nat) :
    (checked p a n).Within Effects.none := by
  unfold checked
  effects [ensureGovernance_within]

def registerZkAcePolicy := checked .ace

theorem registerZkAcePolicy_refusal (a : AccountId) (n : Option Nat) (w : World State) :
    (registerZkAcePolicy a n).run w = .error (reason a n w) := checked_refusal _ _ _ _

theorem registerZkAcePolicy_within (a : AccountId) (n : Option Nat) :
    (registerZkAcePolicy a n).Within Effects.none := checked_within _ _ _

isi "iroha.privacy.register_zk_ace_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RegisterPrivacyZkAcePolicyV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_zk_ace_protocol",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::fn compiled_zk_ace_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_engines/zk_ace.rs::pub const ZK_ACE_FULL_ENGINE_AVAILABLE_V1:"]
  model := registerZkAcePolicy
  refusal := [registerZkAcePolicy_refusal]
  effects := [registerZkAcePolicy_within]

def rotateZkAcePolicy := checked .ace

theorem rotateZkAcePolicy_refusal (a : AccountId) (n : Option Nat) (w : World State) :
    (rotateZkAcePolicy a n).run w = .error (reason a n w) := checked_refusal _ _ _ _

theorem rotateZkAcePolicy_within (a : AccountId) (n : Option Nat) :
    (rotateZkAcePolicy a n).Within Effects.none := checked_within _ _ _

isi "iroha.privacy.rotate_zk_ace_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RotatePrivacyZkAcePolicyV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_zk_ace_protocol",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::fn compiled_zk_ace_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_engines/zk_ace.rs::pub const ZK_ACE_FULL_ENGINE_AVAILABLE_V1:"]
  model := rotateZkAcePolicy
  refusal := [rotateZkAcePolicy_refusal]
  effects := [rotateZkAcePolicy_within]

def revokeZkAcePolicy := checked .ace

theorem revokeZkAcePolicy_refusal (a : AccountId) (n : Option Nat) (w : World State) :
    (revokeZkAcePolicy a n).run w = .error (reason a n w) := checked_refusal _ _ _ _

theorem revokeZkAcePolicy_within (a : AccountId) (n : Option Nat) :
    (revokeZkAcePolicy a n).Within Effects.none := checked_within _ _ _

isi "iroha.privacy.revoke_zk_ace_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RevokePrivacyZkAcePolicyV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_zk_ace_protocol",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::fn compiled_zk_ace_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_engines/zk_ace.rs::pub const ZK_ACE_FULL_ENGINE_AVAILABLE_V1:"]
  model := revokeZkAcePolicy
  refusal := [revokeZkAcePolicy_refusal]
  effects := [revokeZkAcePolicy_within]

def registerVegaIssuer := checked .vega

theorem registerVegaIssuer_refusal (a : AccountId) (n : Option Nat) (w : World State) :
    (registerVegaIssuer a n).run w = .error (reason a n w) := checked_refusal _ _ _ _

theorem registerVegaIssuer_within (a : AccountId) (n : Option Nat) :
    (registerVegaIssuer a n).Within Effects.none := checked_within _ _ _

isi "iroha.privacy.register_vega_issuer.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RegisterPrivacyVegaIssuerV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_vega_protocol",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1("]
  model := registerVegaIssuer
  refusal := [registerVegaIssuer_refusal]
  effects := [registerVegaIssuer_within]

def rotateVegaIssuer := checked .vega

theorem rotateVegaIssuer_refusal (a : AccountId) (n : Option Nat) (w : World State) :
    (rotateVegaIssuer a n).run w = .error (reason a n w) := checked_refusal _ _ _ _

theorem rotateVegaIssuer_within (a : AccountId) (n : Option Nat) :
    (rotateVegaIssuer a n).Within Effects.none := checked_within _ _ _

isi "iroha.privacy.rotate_vega_issuer.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RotatePrivacyVegaIssuerV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_vega_protocol",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1("]
  model := rotateVegaIssuer
  refusal := [rotateVegaIssuer_refusal]
  effects := [rotateVegaIssuer_within]

def revokeVegaIssuer := checked .vega

theorem revokeVegaIssuer_refusal (a : AccountId) (n : Option Nat) (w : World State) :
    (revokeVegaIssuer a n).run w = .error (reason a n w) := checked_refusal _ _ _ _

theorem revokeVegaIssuer_within (a : AccountId) (n : Option Nat) :
    (revokeVegaIssuer a n).Within Effects.none := checked_within _ _ _

isi "iroha.privacy.revoke_vega_issuer.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RevokePrivacyVegaIssuerV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn require_admitted_vega_protocol",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1("]
  model := revokeVegaIssuer
  refusal := [revokeVegaIssuer_refusal]
  effects := [revokeVegaIssuer_within]

end Iroha.Isi.Privacy.PolicyClosed

import Iroha.Isi.Privacy.Roots

/-! ZK-AMS registry preflight. No native ZK-AMS engine exists, so compiled profile admission
returns before the first registry lookup or budget write. -/
namespace Iroha.Isi.Privacy.Registry

structure Bootstrap where
  issuer : Nat
  registry : Nat
  policy : Nat
  key : Nat
  policyDigest : Nat
  root : Nat
  epoch : Nat
  deriving DecidableEq

def Bootstrap.group (b : Bootstrap) : RootGroup := ⟨.ams, .registry b.issuer b.registry b.policy, .registry⟩

structure Crypto where
  frameBytes : Bootstrap → Option Nat
  p256Point : Nat → Bool

structure State where
  ctx : BlockCtx
  budget : Budget

def checks (c : Crypto) (a : AccountId) (b : Bootstrap) (w : World State) : List (Bool × Err) :=
  let bytes := c.frameBytes b
  [(w.fam.ctx.initialGenesis || w.authz.holds a canEnactGovernance, .unauthorized),
   (bytes.isSome && decide (bytes.getD 0 ≤ u64Max), .malformed),
   (w.fam.budget.admits (bytes.getD 0), .policy),
   (b.group.valid && b.key != 0 && b.policyDigest != 0 && b.root != 0 && b.epoch == 1, .malformed),
   (c.p256Point b.key, .verification)]

theorem no_ams_profile (m : Protocol → Bool) (rs : Protocol → Option ProtocolPolicy) (h : Nat) :
    admitted m rs .ams h = false := by simp [admitted]

def exec (c : Crypto) (a : AccountId) (b : Bootstrap) : Prog State Unit := do
  let w ← view
  checkAll (checks c a b w)
  fail .closed

theorem refusal (c : Crypto) (a : AccountId) (b : Bootstrap) (w : World State) :
    (exec c a b).run w = .error (firstError .closed (checks c a b w)) := by
  simp only [exec, run_bind, run_view]
  simpa only [run_bind] using checks_then_fail (checks c a b w) .closed w

theorem within (c : Crypto) (a : AccountId) (b : Bootstrap) : (exec c a b).Within Effects.none := by
  unfold exec
  effects [checkAll_within]

isi "iroha.privacy.bootstrap_zk_ams_registry.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for BootstrapPrivacyZkAmsRegistryV1", "crates/iroha_data_model/src/privacy/credentials.rs::impl PrivacyZkAmsRegistryBootstrapV1", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(", "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation(", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := exec
  refusal := [refusal]
  effects := [within]

end Iroha.Isi.Privacy.Registry

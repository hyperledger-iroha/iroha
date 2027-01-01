import Iroha.Isi.Privacy.X509Governance

/-! X.509 trust anchor instruction registrations. -/
namespace Iroha.Isi.Privacy.X509.TrustAnchorInstructions

def register (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) : Prog State Unit :=
  exec .register c a (Record.mk hdr (.anchor input)) none

theorem register_ok (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (w w' : World State) :
    (register c a hdr input).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c .register (Record.mk hdr (.anchor input)) none w, g.1 = true) ∧
      w' = {w with fam := after c .register (Record.mk hdr (.anchor input)) none w} := ok_iff ..

theorem register_effects (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) :
    (register c a hdr input).Within Effects.tables := within _ _ _ _ _

theorem register_authority (h : (register c a hdr input).run w = .ok ((), w')) : Governed State.ctx a w := authority h

theorem register_history (h : (register c a hdr input).run w = .ok ((), w'))
    (row : Cell) (hm : row ∈ w.fam.rows) (hk : row.key.kind ≠ .crl) : row ∈ w'.fam.rows :=
  preserves_history h row hm hk

isi "iroha.privacy.register_zk_x509_trust_anchor.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RegisterPrivacyZkX509TrustAnchorV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn preflight_x509_governance_action_v1<",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn load_privacy_zk_x509_governance_index_v1(",
    "crates/iroha_data_model/src/privacy/credentials.rs::impl PrivacyZkX509TrustAnchorRecordV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn plan_zk_x509_ca_root_append_v1(",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn plan_zk_x509_root_append_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn apply_zk_x509_root_append_v1("]
  model := register
  characterization := [register_ok]
  effects := [register_effects]
  authority := [register_authority]
  invariant := [register_history]

def rotate (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (d : Nat) : Prog State Unit :=
  exec .rotate c a (Record.mk hdr (.anchor input)) (some d)

theorem rotate_ok (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (d : Nat) (w w' : World State) :
    (rotate c a hdr input d).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c .rotate (Record.mk hdr (.anchor input)) (some d) w, g.1 = true) ∧
      w' = {w with fam := after c .rotate (Record.mk hdr (.anchor input)) (some d) w} := ok_iff ..

theorem rotate_effects (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (d : Nat) :
    (rotate c a hdr input d).Within Effects.tables := within _ _ _ _ _

theorem rotate_authority (h : (rotate c a hdr input d).run w = .ok ((), w')) : Governed State.ctx a w := authority h

theorem rotate_history (h : (rotate c a hdr input d).run w = .ok ((), w'))
    (row : Cell) (hm : row ∈ w.fam.rows) (hk : row.key.kind ≠ .crl) : row ∈ w'.fam.rows :=
  preserves_history h row hm hk

theorem rotate_revision (h : (rotate c a hdr input d).run w = .ok ((), w')) :
    ∃ old, latest w.fam.rows .anchor hdr.anchorId 0 = some old ∧
      some d = some old.digest ∧ old.active = true ∧ hdr.epoch = old.epoch + 1 ∧
      hdr.previous = some old.digest ∧ hdr.active = true :=
  revision (r := (Record.mk hdr (.anchor input))) (op := .rotate) h (by decide)

isi "iroha.privacy.rotate_zk_x509_trust_anchor.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RotatePrivacyZkX509TrustAnchorV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn preflight_x509_governance_action_v1<",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn load_privacy_zk_x509_governance_index_v1(",
    "crates/iroha_data_model/src/privacy/credentials.rs::impl PrivacyZkX509TrustAnchorRecordV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_data_model/src/privacy/credentials.rs::pub fn validate_zk_x509_trust_anchor_rotation_v1(",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn plan_zk_x509_ca_root_append_v1(",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn plan_zk_x509_root_append_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn apply_zk_x509_root_append_v1("]
  model := rotate
  characterization := [rotate_ok]
  effects := [rotate_effects]
  authority := [rotate_authority]
  invariant := [rotate_history, rotate_revision]

def revoke (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (d : Nat) : Prog State Unit :=
  exec .revoke c a (Record.mk hdr (.anchor input)) (some d)

theorem revoke_ok (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (d : Nat) (w w' : World State) :
    (revoke c a hdr input d).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
      (∀ g ∈ checks c .revoke (Record.mk hdr (.anchor input)) (some d) w, g.1 = true) ∧
      w' = {w with fam := after c .revoke (Record.mk hdr (.anchor input)) (some d) w} := ok_iff ..

theorem revoke_effects (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor) (d : Nat) :
    (revoke c a hdr input d).Within Effects.tables := within _ _ _ _ _

theorem revoke_authority (h : (revoke c a hdr input d).run w = .ok ((), w')) : Governed State.ctx a w := authority h

theorem revoke_history (h : (revoke c a hdr input d).run w = .ok ((), w'))
    (row : Cell) (hm : row ∈ w.fam.rows) (hk : row.key.kind ≠ .crl) : row ∈ w'.fam.rows :=
  preserves_history h row hm hk

theorem revoke_revision (h : (revoke c a hdr input d).run w = .ok ((), w')) :
    ∃ old, latest w.fam.rows .anchor hdr.anchorId 0 = some old ∧
      some d = some old.digest ∧ old.active = true ∧ hdr.epoch = old.epoch + 1 ∧
      hdr.previous = some old.digest ∧ hdr.active = false :=
  revision (r := (Record.mk hdr (.anchor input))) (op := .revoke) h (by decide)

/-- Even a governed revocation with the correct predecessor cannot proceed once the lineage is full. -/
theorem revocation_at_capacity_counterexample (c : Crypto) (a : AccountId) (hdr : Header) (input : Anchor)
    (d : Nat) (w : World State) (cap : (lineage w.fam.rows .anchor hdr.anchorId 0).length = 64) :
    ¬ ∃ w', (revoke c a hdr input d).run w = .ok ((), w') := by
  rintro ⟨w', h⟩
  have bound := (revocation_capacity (r := (Record.mk hdr (.anchor input))) h (by simp [Record.kind])).2
  change (lineage w.fam.rows .anchor hdr.anchorId 0).length < 64 at bound
  omega

isi "iroha.privacy.revoke_zk_x509_trust_anchor.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for RevokePrivacyZkX509TrustAnchorV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn preflight_x509_governance_action_v1<",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn load_privacy_zk_x509_governance_index_v1(",
    "crates/iroha_data_model/src/privacy/credentials.rs::impl PrivacyZkX509TrustAnchorRecordV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation",
    "crates/iroha_data_model/src/privacy/credentials.rs::pub fn validate_zk_x509_trust_anchor_revocation_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn validate_privacy_zk_x509_trust_anchor_revocation_dependencies_v1("]
  model := revoke
  characterization := [revoke_ok]
  effects := [revoke_effects]
  authority := [revoke_authority]
  invariant := [revoke_history, revoke_revision]
  property := [revocation_at_capacity_counterexample]

end Iroha.Isi.Privacy.X509.TrustAnchorInstructions

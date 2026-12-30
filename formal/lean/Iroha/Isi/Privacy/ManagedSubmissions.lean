import Iroha.Isi.Privacy.ManagedReachable

/-! The three live proof-managed submission roles. Each may use any exact retained anchor;
the new root always extends the stored current frontier. -/
namespace Iroha.Isi.Privacy.Managed.Submit

namespace FcmpTransfer

def exec (c : Evidence) (a : AccountId) (e : Submission.Envelope Statement) : Prog State Unit :=
  run .fcmp c a e

theorem success (c a e) (w w' : World State) : (exec c a e).run w = .ok ((),w') ↔
    Admitted .fcmp c a e w w' := ok_iff .fcmp c a e w w'

theorem effects_bounded (c a e) : (exec c a e).Within Effects.transfers := withinFamily .fcmp c a e

theorem authority (h : (exec c a e).run w = .ok ((),w')) :
    ∃ b src, w.fam.common.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
    a = src.signer ∧ w.fam.common.directIndex = some src.instructionIndex := authorized h

theorem supply (h : (exec c a e).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  conservation h

theorem fresh_inputs (h : (exec c a e).run w = .ok ((),w')) {n} (mem : n ∈ e.statement.inputs) :
    w.fam.spent e.statement.group n = none ∧ (w'.fam.spent e.statement.group n).isSome :=
  ⟨spent_before h mem,spent_after h mem⟩

theorem retained_anchor (h : (exec c a e).run w = .ok ((),w')) :
    ∃ v, Snapshot.load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount = some v ∧
    v.history.any (·.toLink == e.statement.anchor c) = true := anchor_retained h

isi "iroha.privacy.submit_proof.v1" / "FcmpTransfer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn execute_after_admission(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_proof_managed_pool_snapshot_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_proof_managed_origin_sequence_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_proof_managed_pool_retained_root_chain_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_fcmp_plus_plus_action_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::fn validate_fcmp("]
  model := exec
  characterization := [success]
  effects := [effects_bounded]
  authority := [authority]
  conservation := [supply]
  invariant := [fresh_inputs,retained_anchor]

end FcmpTransfer

namespace IvmPrivateNoteTransition

def exec (c : Evidence) (a : AccountId) (e : Submission.Envelope Statement) : Prog State Unit :=
  run .ivm c a e

theorem success (c a e) (w w' : World State) : (exec c a e).run w = .ok ((),w') ↔
    Admitted .ivm c a e w w' := ok_iff .ivm c a e w w'

theorem effects_bounded (c a e) : (exec c a e).Within Effects.transfers := withinFamily .ivm c a e

theorem authority (h : (exec c a e).run w = .ok ((),w')) :
    ∃ b src, w.fam.common.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
    a = src.signer ∧ w.fam.common.directIndex = some src.instructionIndex := authorized h

theorem supply (h : (exec c a e).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  conservation h

theorem fresh_inputs (h : (exec c a e).run w = .ok ((),w')) {n} (mem : n ∈ e.statement.inputs) :
    w.fam.spent e.statement.group n = none ∧ (w'.fam.spent e.statement.group n).isSome :=
  ⟨spent_before h mem,spent_after h mem⟩

theorem retained_anchor (h : (exec c a e).run w = .ok ((),w')) :
    ∃ v, Snapshot.load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount = some v ∧
    v.history.any (·.toLink == e.statement.anchor c) = true := anchor_retained h

isi "iroha.privacy.submit_proof.v1" / "IvmPrivateNoteTransition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn execute_after_admission(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_proof_managed_pool_snapshot_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_proof_managed_origin_sequence_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_proof_managed_pool_retained_root_chain_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_ivm_private_note_action_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::fn validate_ivm_private_note(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_verified_privacy_pool_public_balance_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_privacy_reserve_allowance_update("]
  model := exec
  characterization := [success]
  effects := [effects_bounded]
  authority := [authority]
  conservation := [supply]
  invariant := [fresh_inputs,retained_anchor]

end IvmPrivateNoteTransition

namespace PqMaspTransition

def exec (c : Evidence) (a : AccountId) (e : Submission.Envelope Statement) : Prog State Unit :=
  run .masp c a e

theorem success (c a e) (w w' : World State) : (exec c a e).run w = .ok ((),w') ↔
    Admitted .masp c a e w w' := ok_iff .masp c a e w w'

theorem effects_bounded (c a e) : (exec c a e).Within Effects.transfers := withinFamily .masp c a e

theorem authority (h : (exec c a e).run w = .ok ((),w')) :
    ∃ b src, w.fam.common.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
    a = src.signer ∧ w.fam.common.directIndex = some src.instructionIndex := authorized h

theorem supply (h : (exec c a e).run w = .ok ((),w')) : w'.ledger.supply = w.ledger.supply :=
  conservation h

theorem fresh_inputs (h : (exec c a e).run w = .ok ((),w')) {n} (mem : n ∈ e.statement.inputs) :
    w.fam.spent e.statement.group n = none ∧ (w'.fam.spent e.statement.group n).isSome :=
  ⟨spent_before h mem,spent_after h mem⟩

theorem retained_anchor (h : (exec c a e).run w = .ok ((),w')) :
    ∃ v, Snapshot.load c.tree w.fam.pool e.statement.group w.fam.common.consensus.current.retainedRootCount = some v ∧
    v.history.any (·.toLink == e.statement.anchor c) = true := anchor_retained h

isi "iroha.privacy.submit_proof.v1" / "PqMaspTransition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn execute_after_admission(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_proof_managed_pool_snapshot_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_proof_managed_origin_sequence_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::fn validate_proof_managed_pool_retained_root_chain_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1(",
    "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_pq_masp_action_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::fn validate_pq_masp("]
  model := exec
  characterization := [success]
  effects := [effects_bounded]
  authority := [authority]
  conservation := [supply]
  invariant := [fresh_inputs,retained_anchor]

end PqMaspTransition

end Iroha.Isi.Privacy.Managed.Submit

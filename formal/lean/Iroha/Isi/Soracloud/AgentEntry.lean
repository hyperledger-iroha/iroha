import Iroha.Isi.Soracloud.AgentReach

/-! # Apartment instructions: registration -/

namespace Iroha.Isi.Soracloud.Agent

isi "soracloud::DeploySoracloudAgentApartment" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::DeploySoracloudAgentApartment {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_provenance_payload(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraAgentApartmentRecordV1 {"]
  model := Deploy.exec
  characterization := [Deploy.ok]
  effects := [Deploy.within]
  authority := [Deploy.authority]
  invariant := [Deploy.creates, Deploy.no_replay]

isi "soracloud::RenewSoracloudAgentLease" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RenewSoracloudAgentLease {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn touch_agent_runtime_activity("]
  model := Renew.exec
  characterization := [Renew.ok]
  effects := [Renew.within]
  authority := [Renew.authority]
  invariant := [Renew.extends_]

isi "soracloud::RestartSoracloudAgentApartment" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RestartSoracloudAgentApartment {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::pub fn runtime_status_at_current_height("]
  model := Restart.exec
  characterization := [Restart.ok]
  effects := [Restart.within]
  authority := [Restart.authority]
  invariant := [Restart.advances]

isi "soracloud::RevokeSoracloudAgentPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RevokeSoracloudAgentPolicy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn agent_policy_capability_active("]
  model := Revoke.exec
  characterization := [Revoke.ok]
  effects := [Revoke.within]
  authority := [Revoke.authority]
  invariant := [Revoke.revokes]

isi "soracloud::RequestSoracloudAgentWalletSpend" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RequestSoracloudAgentWalletSpend {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn agent_spend_limit_for_asset_definition<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn wallet_limit_commitment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_agent_asset_definition_literal(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn wallet_day_spent(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn wallet_record_spend(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn wallet_day_bucket("]
  model := Request.exec
  characterization := [Request.ok]
  effects := [Request.within]
  authority := [Request.authority]
  conservation := [Request.no_value]
  invariant := [Request.within_limits, Request.no_replay, Request.replay_bound]

isi "soracloud::ApproveSoracloudAgentWalletSpend" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ApproveSoracloudAgentWalletSpend {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn agent_spend_limit_for_asset_definition<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn wallet_limit_commitment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn wallet_record_spend("]
  model := Approve.exec
  characterization := [Approve.ok]
  effects := [Approve.within]
  authority := [Approve.authority]
  conservation := [Approve.no_value]
  invariant := [Approve.consumes, Approve.no_replay, Approve.replay_bound]

isi "soracloud::EnqueueSoracloudAgentMessage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::EnqueueSoracloudAgentMessage {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn validate_agent_mailbox_payload("]
  model := Enqueue.exec
  characterization := [Enqueue.ok]
  effects := [Enqueue.within]
  authority := [Enqueue.authority]
  invariant := [Enqueue.ordered]

isi "soracloud::AcknowledgeSoracloudAgentMessage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::AcknowledgeSoracloudAgentMessage {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event("]
  model := Ack.exec
  characterization := [Ack.ok]
  effects := [Ack.within]
  authority := [Ack.authority]
  invariant := [Ack.consumes, Ack.no_replay]

isi "soracloud::AllowSoracloudAgentAutonomyArtifact" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::AllowSoracloudAgentAutonomyArtifact {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn parse_agent_hash_like("]
  model := Allow.exec
  characterization := [Allow.ok]
  effects := [Allow.within]
  authority := [Allow.authority]
  invariant := [Allow.allows]

isi "soracloud::RunSoracloudAgentAutonomy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RunSoracloudAgentAutonomy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn projected_agent_persistent_state_total_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn autonomy_checkpoint_value_size("]
  model := Run.exec
  characterization := [Run.ok]
  effects := [Run.within]
  authority := [Run.authority]
  invariant := [Run.spends]

isi "soracloud::RecordSoracloudAgentAutonomyExecution" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RecordSoracloudAgentAutonomyExecution {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_agent_apartment_audit_event(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::fn validate_autonomy_execution_attribution("]
  model := Execution.exec
  characterization := [Execution.ok]
  effects := [Execution.within]
  authority := [Execution.authority]
  invariant := [Execution.records, Execution.no_replay, Execution.receipt_once]

end Iroha.Isi.Soracloud.Agent

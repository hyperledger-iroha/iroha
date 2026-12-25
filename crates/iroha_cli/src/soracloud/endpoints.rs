//! The mutating Torii endpoints of this CLI, and the instructions that each of them drafts.
//!
//! Torii drafts the instructions of a mutation and the CLI signs them with the account key. An
//! endpoint must not obtain that signature for anything else, such as a transfer or the mutation
//! of another endpoint, so this table names the exact instruction types of each one. It also reads
//! the signature inside each of them, which must be one that the request itself carried.

use iroha::data_model::isi::{soracloud, wire_id_of};

use super::{InstructionBox, ManifestProvenance, MutationMode};

/// One instruction type that a draft may contain.
#[derive(Clone, Copy, Debug)]
struct Drafted {
    /// Reads the registered wire ID.
    wire_id: fn() -> Option<&'static str>,
    /// Reads the signature that authorizes an instruction of this type.
    provenance: fn(&InstructionBox) -> Option<&ManifestProvenance>,
}

macro_rules! drafted {
    ($instruction:ty) => {
        Drafted {
            wire_id: wire_id_of::<$instruction>,
            provenance: |drafted| {
                drafted
                    .as_any()
                    .downcast_ref::<$instruction>()
                    .map(|typed| &typed.provenance)
            },
        }
    };
}

/// One mutating endpoint.
#[derive(Clone, Copy, Debug)]
pub(super) struct MutationEndpoint {
    /// Path below the Torii base URL.
    pub(super) path: &'static str,
    /// The instruction types that a draft may contain.
    instructions: &'static [Drafted],
}

impl MutationEndpoint {
    /// Whether a draft of this endpoint may contain the instruction with this wire ID.
    pub(super) fn drafts(self, wire_id: &str) -> bool {
        self.instructions
            .iter()
            .any(|drafted| (drafted.wire_id)() == Some(wire_id))
    }

    /// The signature that authorizes one drafted instruction of this endpoint.
    pub(super) fn provenance(self, instruction: &InstructionBox) -> Option<&ManifestProvenance> {
        self.instructions
            .iter()
            .find_map(|drafted| (drafted.provenance)(instruction))
    }
}

macro_rules! endpoints {
    ($($name:ident: $path:literal => [$($instruction:ty),+];)+) => {
        $(
            #[doc = concat!("`/", $path, "`.")]
            pub(super) const $name: MutationEndpoint = MutationEndpoint {
                path: $path,
                instructions: &[$(drafted!($instruction)),+],
            };
        )+
        #[cfg(test)]
        const ALL: &[MutationEndpoint] = &[$($name),+];
    };
}

endpoints! {
    DEPLOY: "v1/soracloud/deploy" => [soracloud::DeploySoracloudService];
    UPGRADE: "v1/soracloud/upgrade" => [soracloud::UpgradeSoracloudService];
    APP_DEPLOY: "v1/soracloud/apps/deploy" => [
        soracloud::DeploySoracloudService,
        soracloud::UpgradeSoracloudService,
        soracloud::DeploySoracloudAppInfra
    ];
    APP_UPGRADE: "v1/soracloud/apps/upgrade" => [
        soracloud::DeploySoracloudService,
        soracloud::UpgradeSoracloudService,
        soracloud::UpgradeSoracloudAppInfra
    ];
    ROLLBACK: "v1/soracloud/rollback" => [soracloud::RollbackSoracloudService];
    ROLLOUT: "v1/soracloud/rollout" => [soracloud::AdvanceSoracloudRollout];
    CONFIG_SET: "v1/soracloud/service/config/set" => [soracloud::SetSoracloudServiceConfig];
    CONFIG_DELETE: "v1/soracloud/service/config/delete" => [soracloud::DeleteSoracloudServiceConfig];
    SECRET_SET: "v1/soracloud/service/secret/set" => [soracloud::SetSoracloudServiceSecret];
    SECRET_DELETE: "v1/soracloud/service/secret/delete" => [soracloud::DeleteSoracloudServiceSecret];
    AGENT_DEPLOY: "v1/soracloud/agent/deploy" => [soracloud::DeploySoracloudAgentApartment];
    AGENT_LEASE_RENEW: "v1/soracloud/agent/lease/renew" => [soracloud::RenewSoracloudAgentLease];
    AGENT_RESTART: "v1/soracloud/agent/restart" => [soracloud::RestartSoracloudAgentApartment];
    AGENT_WALLET_SPEND: "v1/soracloud/agent/wallet/spend" => [
        soracloud::RequestSoracloudAgentWalletSpend
    ];
    AGENT_WALLET_APPROVE: "v1/soracloud/agent/wallet/approve" => [
        soracloud::ApproveSoracloudAgentWalletSpend
    ];
    AGENT_POLICY_REVOKE: "v1/soracloud/agent/policy/revoke" => [
        soracloud::RevokeSoracloudAgentPolicy
    ];
    AGENT_MESSAGE_SEND: "v1/soracloud/agent/message/send" => [
        soracloud::EnqueueSoracloudAgentMessage
    ];
    AGENT_MESSAGE_ACK: "v1/soracloud/agent/message/ack" => [
        soracloud::AcknowledgeSoracloudAgentMessage
    ];
    AGENT_AUTONOMY_ALLOW: "v1/soracloud/agent/autonomy/allow" => [
        soracloud::AllowSoracloudAgentAutonomyArtifact
    ];
    TRAINING_JOB_START: "v1/soracloud/training/job/start" => [soracloud::StartSoracloudTrainingJob];
    TRAINING_JOB_CHECKPOINT: "v1/soracloud/training/job/checkpoint" => [
        soracloud::CheckpointSoracloudTrainingJob
    ];
    TRAINING_JOB_RETRY: "v1/soracloud/training/job/retry" => [soracloud::RetrySoracloudTrainingJob];
    MODEL_ARTIFACT_REGISTER: "v1/soracloud/model/artifact/register" => [
        soracloud::RegisterSoracloudModelArtifact
    ];
    MODEL_WEIGHT_REGISTER: "v1/soracloud/model/weight/register" => [
        soracloud::RegisterSoracloudModelWeight
    ];
    MODEL_WEIGHT_PROMOTE: "v1/soracloud/model/weight/promote" => [
        soracloud::PromoteSoracloudModelWeight
    ];
    MODEL_WEIGHT_ROLLBACK: "v1/soracloud/model/weight/rollback" => [
        soracloud::RollbackSoracloudModelWeight
    ];
    MODEL_UPLOAD_REGISTER: "v1/soracloud/model/upload/register" => [
        soracloud::RegisterSoracloudUploadedModelBundle,
        soracloud::FinalizeSoracloudUploadedModelBundle
    ];
    HF_LEASE_JOIN: "v1/soracloud/hf/lease/join" => [soracloud::JoinSoracloudHfSharedLease];
    HF_LEASE_LEAVE: "v1/soracloud/hf/lease/leave" => [soracloud::LeaveSoracloudHfSharedLease];
    HF_LEASE_RENEW: "v1/soracloud/hf/lease/renew" => [soracloud::RenewSoracloudHfSharedLease];
}

/// The endpoint that releases one service.
pub(super) const fn service_release(mode: MutationMode) -> MutationEndpoint {
    match mode {
        MutationMode::Deploy => DEPLOY,
        MutationMode::Upgrade => UPGRADE,
    }
}

/// The endpoint that releases one app with its services.
pub(super) const fn app_release(mode: MutationMode) -> MutationEndpoint {
    match mode {
        MutationMode::Deploy => APP_DEPLOY,
        MutationMode::Upgrade => APP_UPGRADE,
    }
}

#[cfg(test)]
mod tests {
    use iroha::data_model::isi::registry::is_instruction_wire_id_registered;

    use super::*;

    fn all() -> impl Iterator<Item = MutationEndpoint> {
        ALL.iter().copied()
    }

    /// An unregistered type would never match, and its endpoint would refuse every draft.
    #[test]
    fn every_endpoint_names_registered_instructions() {
        for endpoint in all() {
            assert!(endpoint.path.starts_with("v1/soracloud/"));
            for drafted in endpoint.instructions {
                let wire_id = (drafted.wire_id)().expect(endpoint.path);
                assert!(is_instruction_wire_id_registered(wire_id), "{wire_id}");
                assert!(endpoint.drafts(wire_id), "{wire_id}");
            }
        }
    }

    #[test]
    fn an_endpoint_drafts_nothing_of_another_endpoint() {
        let transfer = wire_id_of::<iroha::data_model::isi::TransferBox>().unwrap();
        for endpoint in all() {
            assert!(!endpoint.drafts(transfer), "{}", endpoint.path);
            assert!(!endpoint.drafts("soracloud::"), "{}", endpoint.path);
        }
        let deploy = wire_id_of::<soracloud::DeploySoracloudService>().unwrap();
        assert!(DEPLOY.drafts(deploy) && APP_UPGRADE.drafts(deploy));
        for endpoint in [UPGRADE, AGENT_DEPLOY, HF_LEASE_JOIN] {
            assert!(!endpoint.drafts(deploy), "{}", endpoint.path);
        }
    }
}

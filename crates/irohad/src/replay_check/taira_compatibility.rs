//! Offline Taira compatibility derives from one successful isolated replay.
//! It describes no running peer and grants no vote, custody or activation authority.

use super::{
    Config, MainError, ReplayCheckOutcome, ReplayCheckReport, ReplayCheckStart,
    ReplayHistoryConflict, ReportResult, State, UpgradeCheckpointV1, failure,
};
use crate::compatibility_probe::{DiagnosticBuildIdentityV1, NodeConfigIdentityV1, hex_hash};
use error_stack::ResultExt as _;
use iroha_core::{
    release_identity::{CompiledBuildMetadata, wire_schema_hash},
    runtime::{attestation, checkpoint, release_catalog},
    state::{StateReadOnly as _, WorldReadOnly as _},
    sumeragi::{
        driver::DriverConfig,
        node::{configuration_fingerprint, replay_check::PreparedReplayIdentity},
    },
};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    sumeragi::PROTOCOL_VERSION,
    sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
};
use norito::{
    codec::Encode as _,
    derive::{JsonDeserialize, JsonSerialize},
};
use std::num::NonZeroUsize;

/// Prepared offline Taira handshake and its exact execution evidence. The
/// diagnostic build may differ from a running validator. The signed boot
/// policy and the policy effective at the tip are intentionally separate.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TairaReplayCompatibilityV1 {
    /// Always `matched_replay`. This is not a release or readiness verdict.
    pub status: String,
    /// Configured local peer and settings for the authenticated restart committee.
    pub node_identity: NodeConfigIdentityV1,
    /// Immutable build identity of the replay executable.
    pub diagnostic_build: DiagnosticBuildIdentityV1,
    /// Prepared native instance, binding network, chain and root scope.
    pub consensus_fingerprint: String,
    /// Prepared native consensus settings and initial epoch.
    pub config_fingerprint: String,
    /// Native wire protocol version.
    pub protocol_version: u16,
    /// Wire schema and ABI identity of this executable.
    pub wire_schema_hash: String,
    /// Handshake digest of restored Nexus, manifests, compliance and original fees.
    pub nexus_policy_digest: String,
    /// Host profiles implemented by the diagnostic release.
    pub host_profiles: Vec<String>,
    /// Host profiles activated in the replayed World.
    pub required_host_profiles: Vec<String>,
    /// Execution policy bound by the original signed genesis handshake.
    pub execution_policy_hash: String,
    /// Nexus/AMX context bound by the original signed genesis handshake.
    pub nexus_amx_context_hash: String,
    /// Effective execution policy of the final restored and replayed State.
    pub active_execution_policy_hash: String,
    /// Committed runtime selection of that same State.
    pub selection_id: String,
    /// Original ratified adoption checkpoint height.
    pub foundation_height: u64,
    /// Original ratified adoption checkpoint hash.
    pub foundation_block_hash: String,
    /// Last block requiring the archived proof reader.
    pub last_archived: u64,
    /// Original block hash at the reader boundary.
    pub archived_block_hash: String,
    /// Final durable height reproduced by this replay.
    pub tip_height: u64,
    /// Final header hash corroborated by the native execution tip and Kura.
    pub tip_hash: String,
    /// Final native execution result.
    pub tip_result: String,
}

fn require_matched_identity(
    report: &ReplayCheckReport,
    tip: u64,
    last_archived: u64,
    prepared: Option<PreparedReplayIdentity>,
    signed: PreparedReplayIdentity,
) -> ReportResult<PreparedReplayIdentity, MainError> {
    if !matches!(report.outcome, ReplayCheckOutcome::Matched)
        || !matches!(report.start, ReplayCheckStart::Snapshot(height) if last_archived < height && height < tip)
        || report.replayed_to != tip
    {
        return Err(failure(
            "Taira compatibility requires a current snapshot and matched successor through the durable tip",
        ));
    }
    prepared.filter(|value| *value == signed).ok_or_else(|| {
        failure("prepared Taira instance or native configuration differs from signed origin")
    })
}

fn missing_requirement(
    support: attestation::ReleaseSupport,
    required: &[[u8; 32]],
    implemented: &[[u8; 32]],
) -> Option<[u8; 32]> {
    match support {
        attestation::ReleaseSupport::Missing(id) => Some(id.0),
        attestation::ReleaseSupport::Supported => required
            .iter()
            .find(|profile| !implemented.contains(profile))
            .copied(),
    }
}

/// Called only by the ordinary CLI replay after its final cold World check.
/// No fallback to configured topology or a synthetic genesis is available.
pub(super) fn capture(
    config: &Config,
    build: CompiledBuildMetadata,
    state: &State,
    report: &ReplayCheckReport,
    tip_height: u64,
    prepared: Option<PreparedReplayIdentity>,
) -> ReportResult<TairaReplayCompatibilityV1, MainError> {
    let network_id = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    let kura = state.kura();
    let origin = kura
        .taira_origin()
        .ok_or_else(|| failure("missing signed Taira origin"))?;
    let boundary = kura
        .taira_encoding_boundary()
        .ok_or_else(|| failure("missing authenticated Taira reader boundary"))?;
    let cut = config
        .snapshot
        .upgrade_checkpoint
        .checkpoint()
        .map_err(failure)?
        .map(|value| UpgradeCheckpointV1::from_config(&value))
        .ok_or_else(|| failure("missing original Taira foundation"))?;
    boundary
        .validate(network_id, cut.height, cut.block_hash)
        .map_err(|error| failure(error.to_string()))?;
    if !state.nexus_runtime_restored_from_snapshot()
        || network_id.as_bytes() != &TAIRA_NETWORK_ID_V1
        || state.network_id_ref() != &network_id
        || state.chain_id_ref() != &config.common.chain
        || config.common.chain.as_ref() != TAIRA_CHAIN_ID_V1
        || origin.header().hash() != config.genesis.expected_hash
        || origin.authority() != &config.genesis.public_key
        || origin.initial_epoch().network_id != network_id
        || origin.initial_epoch().committee.is_empty()
        || kura.upgrade_checkpoint() != Some(&cut)
    {
        return Err(failure(
            "Taira compatibility requires exact restored policy, network, genesis and checkpoint",
        ));
    }
    let view = state
        .try_view_once()
        .map_err(|error| failure(error.to_string()))?;
    let tip = view
        .native_execution_tip()
        .ok_or_else(|| failure("missing final native execution tip"))?;
    let height = NonZeroUsize::new(view.height()).ok_or_else(|| failure("empty final State"))?;
    if tip.root_scope() != SumeragiRootScope::Global
        || tip.height() != tip_height
        || u64::try_from(height.get()).ok() != Some(tip_height)
        || view.latest_block_hash() != Some(tip.iroha_hash())
        || kura.get_durable_block_hash(height) != Some(tip.iroha_hash())
        || checkpoint::committed_anchor(view.world()).is_none_or(|anchor| {
            anchor.record.height != cut.height
                || &anchor.record.block_hash != cut.block_hash.as_ref()
        })
    {
        return Err(failure(
            "Taira replay lost the authenticated foundation or durable execution tip",
        ));
    }
    let selection = view.world().runtime_selection();
    let catalog = release_catalog().map_err(|error| failure(error.to_string()))?;
    if selection.active.is_empty() {
        return Err(failure(
            "release lacks the committed Taira runtime selection",
        ));
    }
    // A raw ID lookup alone cannot establish that a published carrier is unsupported.
    let support = attestation::committed_release_support(catalog, view.world())
        .map_err(|error| failure(error.to_string()))?;
    if support != attestation::release_support(catalog, selection) {
        return Err(failure("Taira release support observations disagree"));
    }
    let selection_id = selection.id().map_err(|error| failure(error.to_string()))?;
    // Prepared::start resolves the local limits for the first ready slot in
    // the restored window. Rotation may have changed its size since genesis.
    let size = view
        .world()
        .consensus_schedule()
        .init_configs(iroha_core::sumeragi::startup::GENESIS_HEIGHT)
        .map_err(|error| failure(error.to_string()))?
        .iter()
        .find_map(|(_, slot)| slot.ready().map(|config| config.committee.n()))
        .ok_or_else(|| failure("no authenticated ready Taira restart committee"))?;
    drop(view);

    // These are the same frozen policy sources as strict startup. Manifest
    // and compliance identities cannot be reloaded from disk after replay.
    let compliance = state
        .lane_compliance_engine()
        .map(|engine| engine.consensus_policy_digest());
    let manifests = state
        .lane_manifests
        .read()
        .baseline_consensus_policy_digest();
    let caps = crate::build_taira_consensus_config_caps(
        &state.nexus_snapshot(),
        origin,
        compliance,
        Some(manifests),
    )
    .change_context(MainError::CheckReplay)?;
    let identity = require_matched_identity(
        report,
        tip_height,
        boundary.last_archived,
        prepared,
        PreparedReplayIdentity {
            consensus_fingerprint: origin.instance().0,
            config_fingerprint: caps.native_config_fingerprint,
        },
    )?;
    let required =
        crate::committed_host_profiles(state).map_err(|error| failure(error.to_string()))?;
    let handshake = origin
        .handshake()
        .map_err(|error| failure(error.to_string()))?;
    let policy = state
        .execution_policy_digest_v1()
        .map_err(|error| failure(error.to_string()))?;
    let diagnostic = build
        .identity()
        .map_err(|error| failure(error.to_string()))?;
    if let Some(id) =
        missing_requirement(support, required.as_slice(), caps.host_profiles.as_slice())
    {
        return Err(
            failure("release lacks a committed Taira runtime definition").attach_opaque(
                ReplayHistoryConflict {
                    outcome: "incompatible".into(),
                    reason: "missing_runtime_definition".into(),
                    network_id,
                    tip_height,
                    tip_hash: hex_hash(tip.iroha_hash()),
                    boundary_height: cut.height,
                    boundary_hash: hex_hash(cut.block_hash),
                    selection_id: Some(hex::encode(selection_id.0)),
                    missing_definition: Some(hex::encode(id)),
                },
            ),
        );
    }
    let node_id = iroha_model_base::peer::PeerId::new(config.common.key_pair.public_key().clone());
    Ok(TairaReplayCompatibilityV1 {
        status: "matched_replay".to_owned(),
        node_identity: NodeConfigIdentityV1 {
            node_fingerprint: hex_hash(Hash::new(node_id.encode())),
            node_id,
            node_config_fingerprint: hex_hash(configuration_fingerprint(
                size,
                &config.sumeragi.local,
                &DriverConfig::default(),
                &config.sumeragi.retired_keys,
            )),
            initial_committee_size: u64::try_from(size)
                .map_err(|error| failure(error.to_string()))?,
            network_id,
            genesis_hash: hex_hash(origin.header().hash()),
        },
        diagnostic_build: DiagnosticBuildIdentityV1 {
            version: diagnostic.version().to_owned(),
            source_revision: diagnostic.source_commit().to_owned(),
            build_fingerprint: hex_hash(diagnostic.build_fingerprint()),
        },
        consensus_fingerprint: hex::encode(identity.consensus_fingerprint),
        config_fingerprint: hex::encode(identity.config_fingerprint),
        protocol_version: PROTOCOL_VERSION,
        wire_schema_hash: hex::encode(wire_schema_hash()),
        nexus_policy_digest: hex::encode(caps.nexus_policy_digest),
        host_profiles: caps
            .host_profiles
            .as_slice()
            .iter()
            .map(hex::encode)
            .collect(),
        required_host_profiles: required.as_slice().iter().map(hex::encode).collect(),
        execution_policy_hash: hex::encode(caps.execution_policy_hash),
        nexus_amx_context_hash: hex::encode(handshake.sumeragi_context.nexus_amx_context_hash),
        active_execution_policy_hash: hex::encode(policy),
        selection_id: hex::encode(selection_id.0),
        foundation_height: cut.height,
        foundation_block_hash: hex_hash(cut.block_hash),
        last_archived: boundary.last_archived,
        archived_block_hash: hex_hash(boundary.archived_block),
        tip_height,
        tip_hash: hex_hash(tip.iroha_hash()),
        tip_result: hex::encode(tip.result().0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_requirement_identifies_only_an_absent_definition_or_profile() {
        use attestation::ReleaseSupport::{Missing, Supported};
        use iroha_data_model::runtime::definition::DefinitionId;
        let available = [[1; 32], [3; 32]];
        let required = [[1; 32], [2; 32]];
        assert_eq!(missing_requirement(Supported, &available, &available), None);
        assert_eq!(
            missing_requirement(Supported, &required, &available),
            Some([2; 32])
        );
        assert_eq!(
            missing_requirement(Missing(DefinitionId([4; 32])), &required, &available),
            Some([4; 32])
        );
    }

    #[test]
    fn taira_identity_requires_prepared_instance_and_config_and_snapshot_successor() {
        let matched = ReplayCheckReport {
            start: ReplayCheckStart::Snapshot(8),
            replayed_to: 9,
            outcome: ReplayCheckOutcome::Matched,
        };
        let signed = PreparedReplayIdentity {
            consensus_fingerprint: [1; 32],
            config_fingerprint: [2; 32],
        };
        let check = |report: &ReplayCheckReport, prepared| {
            require_matched_identity(report, 9, 7, prepared, signed)
        };
        assert_eq!(check(&matched, Some(signed)).unwrap(), signed);
        assert!(check(&matched, None).is_err());
        for wrong in [
            PreparedReplayIdentity {
                consensus_fingerprint: [3; 32],
                ..signed
            },
            PreparedReplayIdentity {
                config_fingerprint: [4; 32],
                ..signed
            },
        ] {
            assert!(check(&matched, Some(wrong)).is_err());
        }
        for start in [
            ReplayCheckStart::Genesis,
            ReplayCheckStart::Snapshot(6),
            ReplayCheckStart::Snapshot(7),
            ReplayCheckStart::Snapshot(9),
        ] {
            assert!(
                check(
                    &ReplayCheckReport {
                        start,
                        ..matched.clone()
                    },
                    Some(signed)
                )
                .is_err()
            );
        }
        assert!(
            check(
                &ReplayCheckReport {
                    replayed_to: 8,
                    ..matched.clone()
                },
                Some(signed)
            )
            .is_err()
        );
        assert!(
            check(
                &ReplayCheckReport {
                    outcome: ReplayCheckOutcome::MissingHistory { height: 9 },
                    ..matched
                },
                Some(signed)
            )
            .is_err()
        );
    }
}

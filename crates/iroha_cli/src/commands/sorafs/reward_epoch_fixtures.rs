//! Shared unit and binary test evidence. Each sample has a real verifier and auditor signature.
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    soranet::incentives::{
        BandwidthConfidenceV1, RelayBandwidthProofPayloadV1, RelayBandwidthProofV1,
        RelayEpochMetricsV1,
    },
};
use iroha_model_base::metadata::Metadata;
use sorafs_orchestrator::incentives::{
    FinalizedRelayEpochV1, RelayEpochEvidenceV1, RelayEpochPolicyV1,
};

pub(super) fn auditor() -> KeyPair {
    KeyPair::try_from_seed(vec![0x57; 32], Algorithm::Ed25519).unwrap()
}
fn verifier() -> KeyPair {
    KeyPair::try_from_seed(vec![0x58; 32], Algorithm::Ed25519).unwrap()
}
pub(super) fn policy() -> RelayEpochPolicyV1 {
    RelayEpochPolicyV1 {
        chain_id: "test-chain".into(),
        network_id: iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                b"iroha-cli-sorafs-test-genesis",
            )),
        ),
        epoch_secs: 3_600,
        auditor: auditor().public_key().clone(),
        measurement_verifiers: vec![AccountId::new(verifier().public_key().clone())],
        measurements_per_verifier: 1,
        measurement_confidence_floor_per_mille: 900,
        verified_share_floor_per_mille: 500,
    }
}
pub(super) fn evidence(metrics: &RelayEpochMetricsV1) -> RelayEpochEvidenceV1 {
    let verifier = verifier();
    let proof = RelayBandwidthProofV1::try_sign(
        RelayBandwidthProofPayloadV1 {
            network_id: policy().network_id,
            relay_id: metrics.relay_id,
            measurement_id: [1; 32],
            epoch: metrics.epoch,
            verified_bytes: metrics.verified_bandwidth_bytes,
            verifier_id: AccountId::new(verifier.public_key().clone()),
            issued_at_unix: u64::from(metrics.epoch) * 3_600,
            confidence: BandwidthConfidenceV1 {
                sample_count: 8,
                jitter_p95_ms: 10,
                confidence_per_mille: metrics.confidence_floor_per_mille,
            },
            metadata: Metadata::default(),
        },
        verifier.private_key(),
    )
    .unwrap();
    RelayEpochEvidenceV1 {
        relay_id: metrics.relay_id,
        epoch: metrics.epoch,
        uptime_seconds: metrics.uptime_seconds,
        compliance: metrics.compliance,
        proofs: vec![proof],
        missed: Vec::new(),
    }
}
pub(super) fn report(metrics: &RelayEpochMetricsV1, budget: [u8; 32]) -> Vec<u8> {
    let report = FinalizedRelayEpochV1::finalize(
        &policy(),
        budget,
        evidence(metrics),
        &auditor(),
        (u64::from(metrics.epoch) + 1) * 3_600,
    )
    .unwrap();
    norito::encode_canonical(&report).unwrap()
}

pub(super) fn reward_config(
    treasury_account: AccountId,
    payout_routes: Vec<sorafs_orchestrator::incentives::RelayPayoutRouteV1>,
) -> sorafs_orchestrator::incentives::RewardConfig {
    let mut config = sorafs_orchestrator::incentives::RewardConfig {
        treasury_account,
        epoch_policy: policy(),
        policy: iroha_data_model::soranet::incentives::RelayBondPolicyV1 {
            minimum_exit_bond: 1_000_u32.into(),
            bond_asset_id: payout_routes[0].bond.bond_asset_id.clone(),
            uptime_floor_per_mille: 900,
        },
        payout_routes,
        base_reward: 100_u32.into(),
        uptime_weight_per_mille: 500,
        bandwidth_weight_per_mille: 500,
        compliance_penalty_basis_points: 0,
        bandwidth_target_bytes: 1_000,
        budget_approval_id: None,
        metrics_log_path: None,
    };
    config.budget_approval_id = Some(config.budget_digest().unwrap());
    config
}

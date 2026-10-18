//! Extensible catalog and dispatch for immutable, compiled execution adapters.
//!
//! This module is not part of any adapter's source commitment. Add later relations here with an exact descriptor. Registration resolves this
//! closed catalog; neither callers nor registrants may upload code, replace parameters or alias IDs.

use super::{error::ExecutionProofErrorV1, proof};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    execution_proofs::{ExecutionProofEnvelopeV1, ExecutionProofProfileV1},
    game::{
        GameAdmissionBodyV1, GameCheckpointV1, GameForcedBatchV1, GameManifestV1, GameOutcomeV1,
        GameParticipantV1, GameTranscriptAnchorV1,
    },
};

#[derive(Clone, Copy)]
enum CompiledAdapterV1 {
    RaceV1,
}
const COMPILED_ADAPTERS_V1: &[CompiledAdapterV1] = &[CompiledAdapterV1::RaceV1];

impl CompiledAdapterV1 {
    fn profile(self) -> ExecutionProofProfileV1 {
        match self {
            Self::RaceV1 => proof::compiled_race_profile_v1(),
        }
    }
    fn resolve(profile_id: &Hash) -> Option<Self> {
        COMPILED_ADAPTERS_V1
            .iter()
            .copied()
            .find(|adapter| adapter.profile().profile_id == *profile_id)
    }
    fn for_manifest(manifest: &GameManifestV1) -> Result<Self, ExecutionProofErrorV1> {
        Self::resolve(&manifest.profile_id).ok_or(ExecutionProofErrorV1::Statement)
    }
    fn for_envelope(envelope: &ExecutionProofEnvelopeV1) -> Result<Self, ExecutionProofErrorV1> {
        Self::resolve(&envelope.profile_id).ok_or(ExecutionProofErrorV1::Envelope)
    }
}

/// Resolve an exact compiled descriptor; registration cannot install code or relax its parameters.
#[must_use]
pub fn compiled_execution_profile_v1(profile: &Hash) -> Option<ExecutionProofProfileV1> {
    CompiledAdapterV1::resolve(profile).map(CompiledAdapterV1::profile)
}

/// Enumerate every compiled descriptor for application-neutral capability discovery.
#[must_use]
pub fn compiled_execution_profiles_v1() -> Vec<ExecutionProofProfileV1> {
    COMPILED_ADAPTERS_V1
        .iter()
        .map(|adapter| adapter.profile())
        .collect()
}

/// Validate application-neutral manifest bounds using its exact immutable compiled adapter.
pub fn validate_game_manifest_v1(manifest: &GameManifestV1) -> Result<(), ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_manifest(manifest)? {
        CompiledAdapterV1::RaceV1 => proof::validate_race_manifest_v1(manifest),
    }
}

/// Validate opaque participant data using the manifest's compiled adapter.
pub fn validate_game_participant_v1(
    manifest: &GameManifestV1,
    data: &[u8],
) -> Result<(), ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_manifest(manifest)? {
        CompiledAdapterV1::RaceV1 => proof::validate_race_participant_v1(manifest, data),
    }
}

/// Return the exact immutable equipment requirements of the compiled adapter.
/// This only describes requirements; the typed wallet clauses must independently authorize them.
pub fn game_resource_requirements_v1(
    manifest: &GameManifestV1,
    data: &[u8],
) -> Result<Vec<iroha_data_model::game::GameResourceRequirementV1>, ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_manifest(manifest)? {
        CompiledAdapterV1::RaceV1 => {
            proof::validate_race_participant_v1(manifest, data)?;
            Ok(Vec::new())
        }
    }
}

/// Validate opaque input batches before accepting their commitments or reveals.
pub fn validate_game_input_v1(
    manifest: &GameManifestV1,
    input: &[u8],
) -> Result<(), ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_manifest(manifest)? {
        CompiledAdapterV1::RaceV1 => proof::validate_race_input_v1(manifest, input),
    }
}

/// Compute the initial state commitment from the exact immutable admission projection.
pub fn initial_game_state_root_v1(
    network: &NetworkId,
    manifest: &GameManifestV1,
    admission: &GameAdmissionBodyV1,
) -> Result<Hash, ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_manifest(manifest)? {
        CompiledAdapterV1::RaceV1 => {
            proof::initial_race_manifest_state_root_v1(network, manifest, admission)
        }
    }
}

/// Verify execution and return only the adapter-authenticated generic outcome.
pub fn verify_execution_proof_v1(
    envelope: &ExecutionProofEnvelopeV1,
) -> Result<GameOutcomeV1, ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_envelope(envelope)? {
        CompiledAdapterV1::RaceV1 => proof::verify_race_outcome_v1(envelope),
    }
}

/// Verify execution and its binding to every retained checkpoint, forced input and removal.
pub fn verify_game_proof_for_history_v1(
    envelope: &ExecutionProofEnvelopeV1,
    manifest: &GameManifestV1,
    outcome: &GameOutcomeV1,
    checkpoint: Option<&GameCheckpointV1>,
    anchors: &[GameTranscriptAnchorV1],
    batches: &[GameForcedBatchV1],
    participants: &[GameParticipantV1],
    epoch: u64,
) -> Result<(), ExecutionProofErrorV1> {
    match CompiledAdapterV1::for_envelope(envelope)? {
        CompiledAdapterV1::RaceV1 => proof::verify_race_proof_for_history_v1(
            envelope,
            manifest,
            outcome,
            checkpoint,
            anchors,
            batches,
            participants,
            epoch,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, HashOf, KeyPair};
    use iroha_data_model::{
        account::AccountId,
        block::BlockHeader,
        execution_proofs::{RaceReplayV1, RaceResultV1, RaceStateV1, RaceTrackV1},
        game::{GameAccessV1, GameAdmissionParticipantV1, GamePayoutPolicyV1},
    };
    use norito::codec::Encode;

    fn race_admission(players: u8) -> GameAdmissionBodyV1 {
        GameAdmissionBodyV1 {
            version: 1,
            participants: (0..players)
                .map(|slot| {
                    let wallet = KeyPair::try_from_seed(vec![slot + 1; 32], Algorithm::Ed25519)
                        .expect("fixture wallet");
                    let input = KeyPair::try_from_seed(vec![slot + 65; 32], Algorithm::Ed25519)
                        .expect("fixture input key");
                    GameAdmissionParticipantV1 {
                        deposit: iroha_crypto::numeric::Quantity::zero(),
                        account: AccountId::new(wallet.public_key().clone()),
                        input_key: input.public_key().clone(),
                        application_data: vec![slot % 6],
                    }
                })
                .collect(),
            wagers: Vec::new(),
            resources: Vec::new(),
        }
    }

    #[test]
    fn catalog_retains_exact_unique_descriptors_and_rejects_uncompiled_ids() {
        let profiles = compiled_execution_profiles_v1();
        assert!(!profiles.is_empty());
        let mut identifiers = std::collections::BTreeSet::new();
        for profile in profiles {
            assert!(identifiers.insert(profile.profile_id));
            assert_eq!(
                compiled_execution_profile_v1(&profile.profile_id),
                Some(profile)
            );
        }
        assert_eq!(
            compiled_execution_profile_v1(&proof::race_profile_id_v1()),
            Some(proof::compiled_race_profile_v1())
        );
        assert_eq!(
            identifiers.len(),
            1,
            "first release exposes one compiled stock relation"
        );
        assert!(!proof::compiled_race_profile_v1().qualified);
        assert!(
            compiled_execution_profile_v1(&Hash::new(b"uncompiled-execution-profile")).is_none()
        );
    }

    #[test]
    fn compiled_catalog_binds_rules_and_rejects_unknown_manifest_ids() {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"generic-execution-registry-parity-network"),
        ));
        let mut manifest = GameManifestV1 {
            version: 1,
            application_id: Hash::new(b"application-independent-registry-fixture"),
            profile_id: proof::race_profile_id_v1(),
            application_parameters: RaceTrackV1::NeonTokyo.encode(),
            min_participants: 2,
            max_participants: 8,
            batch_ticks: 6,
            max_ticks: 5400,
            max_input_bytes: 12,
            max_participant_data_bytes: 1,
            access: GameAccessV1::Public,
            payout_policy: GamePayoutPolicyV1::NoPayout,
        };
        let admission = race_admission(8);
        let mut genesis = None;
        for profile in compiled_execution_profiles_v1() {
            manifest.profile_id = profile.profile_id;
            validate_game_manifest_v1(&manifest).unwrap();
            assert_eq!(profile.version, 1, "typed profile schema remains V1");
            assert_eq!(profile.rules_hash, proof::race_rules_hash_v1());
            for slot in 0..6 {
                validate_game_participant_v1(&manifest, &[slot]).unwrap();
            }
            assert!(validate_game_participant_v1(&manifest, &[6]).is_err());
            validate_game_input_v1(&manifest, &[0; 12]).unwrap();
            assert!(validate_game_input_v1(&manifest, &[255; 12]).is_err());
            let root = initial_game_state_root_v1(&network, &manifest, &admission).unwrap();
            assert_eq!(*genesis.get_or_insert(root), root);
        }
        manifest.payout_policy = GamePayoutPolicyV1::VerifiedAllocations;
        assert!(
            validate_game_manifest_v1(&manifest).is_err(),
            "stock Race cannot authenticate allocation awards"
        );
        manifest.payout_policy = GamePayoutPolicyV1::NoPayout;
        manifest.profile_id = Hash::new(b"caller-supplied-unknown-profile");
        assert!(validate_game_manifest_v1(&manifest).is_err());
        assert!(validate_game_input_v1(&manifest, &[0; 12]).is_err());
        assert!(initial_game_state_root_v1(&network, &manifest, &admission).is_err());
    }

    #[test]
    fn genesis_requires_valid_complete_admission_and_preserves_stock_race_state() {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"admission-bound-race-genesis-network"),
        ));
        let manifest = GameManifestV1 {
            version: 1,
            application_id: Hash::new(b"admission-bound-race-genesis"),
            profile_id: proof::race_profile_id_v1(),
            application_parameters: RaceTrackV1::NeonTokyo.encode(),
            min_participants: 2,
            max_participants: 8,
            batch_ticks: 6,
            max_ticks: 5400,
            max_input_bytes: 12,
            max_participant_data_bytes: 1,
            access: GameAccessV1::Public,
            payout_policy: GamePayoutPolicyV1::NoPayout,
        };
        let admitted = race_admission(2);
        let expected = proof::race_state_root_v1(
            &network,
            &super::super::initial_race_state_v1(RaceTrackV1::NeonTokyo, 2).unwrap(),
        );
        assert_eq!(
            initial_game_state_root_v1(&network, &manifest, &admitted).unwrap(),
            expected
        );
        let mut wrong_version = admitted.clone();
        wrong_version.version = 2;
        let mut wrong_skin = admitted.clone();
        wrong_skin.participants[1].application_data = vec![6];
        let mut repeated_input = admitted.clone();
        repeated_input.participants[1].input_key = repeated_input.participants[0].input_key.clone();
        let mut repeated_wallet = admitted.clone();
        repeated_wallet.participants[1].account = repeated_wallet.participants[0].account.clone();
        let mut missing_slot = admitted;
        missing_slot.participants.pop();
        for invalid in [
            wrong_version,
            wrong_skin,
            repeated_input,
            repeated_wallet,
            missing_slot,
            race_admission(9),
        ] {
            assert!(
                initial_game_state_root_v1(&network, &manifest, &invalid).is_err(),
                "invalid admission must not yield a genesis root"
            );
        }
    }

    #[test]
    fn browser_race_adapter_vectors_match_native_codec_and_transcript_commitments() {
        use norito::json::{self, JsonDeserialize, Value};

        fn hex(bytes: &[u8]) -> String {
            bytes.iter().map(|byte| format!("{byte:02X}")).collect()
        }
        fn check<T: Encode + JsonDeserialize>(row: &Value) -> T {
            let value: T = json::from_value(row["value"].clone()).unwrap();
            assert_eq!(hex(&value.encode()), row["encoded_hex"].as_str().unwrap());
            value
        }
        let fixture: Value = json::from_str(include_str!(
            "../../../../javascript/iroha_js/test/fixtures/race-v1-codec.json"
        ))
        .unwrap();
        let network: NetworkId = json::from_value(fixture["network_id"].clone()).unwrap();
        let rows = fixture["vectors"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        for row in rows {
            let digest = match row["name"].as_str().unwrap() {
                "RaceTrackV1" => {
                    check::<RaceTrackV1>(row);
                    None
                }
                "RaceStateV1" => Some(proof::race_state_root_v1(
                    &network,
                    &check::<RaceStateV1>(row),
                )),
                "RaceReplayV1" => Some(proof::race_transcript_root_v1(
                    &network,
                    &check::<RaceReplayV1>(row),
                )),
                "RaceResultV1" => {
                    check::<RaceResultV1>(row);
                    None
                }
                unexpected => panic!("unknown native adapter fixture {unexpected}"),
            };
            if let Some(digest) = digest {
                assert_eq!(
                    hex(digest.as_ref()),
                    row["gameplay_digest_hex"].as_str().unwrap()
                );
            }
        }
    }
}

//! Original race lobby shared by the migration, snapshot and keyed capture controls.

use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    asset::AssetDefinitionId,
    execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
    game::{
        GameAccessV1, GameManifestV1, GamePayoutPolicyV1, GamePhaseV1, GameSessionRecordV1,
        game_custody_account_v1, game_dispute_root_v1, game_message_hash_v1,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;

/// A lobby without stakes or participants on a fixed fixture network.
pub(crate) fn original_session_for_test(id: Hash) -> GameSessionRecordV1 {
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::prehashed([3; 32]),
    ));
    let asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("session", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let manifest = GameManifestV1 {
        version: 1,
        application_id: Hash::new(b"session-migration"),
        profile_id: iroha_core_privacy::execution_proofs::race_profile_id_v1(),
        application_parameters: norito::codec::encode_adaptive(&RaceTrackV1::NeonTokyo),
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: RACE_MAX_TICKS_V1,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::NoPayout,
    };
    let mut row = GameSessionRecordV1 {
        version: 1,
        network_id: network,
        session_id: id,
        profile_id: manifest.profile_id,
        manifest_hash: game_message_hash_v1(&network, "session-manifest", &manifest),
        manifest,
        stake: Quantity::zero(),
        payout_scale: 0,
        custody: game_custody_account_v1(&network, &id, &asset),
        asset_definition: asset,
        liability: Quantity::zero(),
        payout_claims: vec![],
        item_stakes: vec![],
        resources: vec![],
        participants: vec![],
        roster_hash: Hash::new([]),
        phase: GamePhaseV1::Lobby,
        revision: 1,
        epoch: 0,
        deadline_height: 10,
        checkpoint: None,
        pending_certificate: None,
        next_tick: 0,
        input_commitments: vec![],
        input_reveals: vec![],
        transcript_anchors: vec![],
        forced_batches: vec![],
        dispute_root: Hash::new([]),
        verification_id: None,
        terminal_at_height: None,
        result: None,
    };
    row.dispute_root = game_dispute_root_v1(&row);
    row
}

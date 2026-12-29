use super::*;
use iroha_core::sumeragi::consensus::{
    Evidence, EvidenceKind, EvidencePayload, Phase, Vote, default_chain_order_hash,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    block::BlockHeader,
    consensus::VrfEpochRecord,
    nexus::{DataSpaceId, LaneId},
    parameter::system::SumeragiNposParameters,
    peer::PeerId,
    prelude::ChainId,
};
use norito::codec::Encode as _;
use std::sync::{LazyLock, Mutex};
static MODE_TAG_GUARD: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
fn checked_consensus_bls_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).unwrap()
}
#[test]
fn checked_consensus_bls_keypair_uses_fallible_seed_derivation() {
    let first = checked_consensus_bls_keypair(0x80);
    let repeat = checked_consensus_bls_keypair(0x80);
    let second = checked_consensus_bls_keypair(0x81);
    assert_eq!(first.algorithm(), Algorithm::BlsNormal);
    assert_eq!(first.public_key(), repeat.public_key());
    assert_ne!(first.public_key(), second.public_key());
}
fn test_state_with_peer(peer: PeerId) -> iroha_core::state::State {
    let kura = iroha_core::kura::Kura::blank_kura_for_testing();
    let query = iroha_core::query::store::LiveQueryStore::start_test();
    let state =
        iroha_core::state::State::new_for_testing(iroha_core::state::World::default(), kura, query);
    let mut block = state.commit_topology.block();
    block.push(peer);
    block.commit();
    state
}
fn make_vote(
    chain_id: &ChainId,
    mode_tag: &str,
    keypair: &KeyPair,
    height: u64,
    view: u64,
    seed: u8,
) -> Vote {
    let hash = Hash::prehashed([seed; 32]);
    let mut vote = Vote {
        phase: Phase::Prepare,
        block_hash: HashOf::from_untyped_unchecked(hash),
        parent_state_root: Hash::prehashed([0u8; Hash::LENGTH]),
        post_state_root: Hash::prehashed([0u8; Hash::LENGTH]),
        height,
        view,
        epoch: 0,
        chain_order_hash: default_chain_order_hash(),
        rechain_seq: 0,
        highest_qc: None,
        signer: 0,
        bls_sig: Vec::new(),
    };
    let preimage = iroha_core::sumeragi::consensus::vote_preimage(chain_id, mode_tag, &vote);
    let signature = Signature::try_new(keypair.private_key(), &preimage).unwrap();
    let payload = signature.payload().to_vec();
    vote.bls_sig = payload;
    vote
}
fn sample_evidence(chain_id: &ChainId, keypair: &KeyPair) -> Evidence {
    let (mode_tag, _, _, _) = iroha_core::sumeragi::status::mode_tags();
    let v1 = make_vote(chain_id, mode_tag.as_str(), keypair, 10, 3, 0x11);
    let v2 = make_vote(chain_id, mode_tag.as_str(), keypair, 10, 3, 0x22);
    Evidence {
        kind: EvidenceKind::DoublePrepare,
        payload: EvidencePayload::DoubleVote { v1, v2 },
    }
}
#[test]
fn decode_evidence_hex_accepts_plain_and_prefixed() {
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let keypair = checked_consensus_bls_keypair(0x82);
    let ev = sample_evidence(&chain_id, &keypair);
    let encoded = norito::to_bytes(&ev).unwrap();
    let plain = hex::encode(&encoded);
    let prefixed = format!("0x{plain}");
    let decoded_plain = decode_evidence_hex(&plain).unwrap();
    let decoded_prefixed = decode_evidence_hex(&prefixed).unwrap();
    assert_eq!(decoded_plain.kind, EvidenceKind::DoublePrepare);
    assert_eq!(decoded_prefixed.kind, EvidenceKind::DoublePrepare);
}
#[test]
fn decode_evidence_hex_rejects_invalid_hex() {
    let err = decode_evidence_hex("not-a-hex").unwrap_err();
    assert!(matches!(
        err,
        Error::AppQueryValidation {
            code: "invalid_consensus_evidence",
            ..
        }
    ));
}
#[test]
fn decode_evidence_hex_rejects_truncated_payload() {
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let keypair = checked_consensus_bls_keypair(0x83);
    let ev = sample_evidence(&chain_id, &keypair);
    let mut encoded = norito::to_bytes(&ev).unwrap();
    encoded.pop();
    let truncated = hex::encode(&encoded);
    let err = decode_evidence_hex(&truncated).unwrap_err();
    assert!(matches!(
        err,
        Error::AppQueryValidation {
            code: "invalid_consensus_evidence",
            ..
        }
    ));
}
#[test]
fn decode_evidence_hex_ignores_whitespace() {
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let keypair = checked_consensus_bls_keypair(0x84);
    let ev = sample_evidence(&chain_id, &keypair);
    let encoded = norito::to_bytes(&ev).unwrap();
    let hex = hex::encode(&encoded);
    let mut spaced = String::from("0x");
    for (idx, chunk) in hex.as_bytes().chunks(4).enumerate() {
        if idx > 0 {
            if idx % 2 == 0 {
                spaced.push('\n');
            } else {
                spaced.push(' ');
            }
        }
        spaced.push_str(std::str::from_utf8(chunk).unwrap());
    }
    let decoded = decode_evidence_hex(&spaced).unwrap();
    assert_eq!(decoded.kind, EvidenceKind::DoublePrepare);
}
#[test]
fn evidence_horizon_filter_rejects_stale_subject_heights() {
    assert!(evidence_within_horizon(10, None, Some(1)));
    assert!(evidence_within_horizon(10, Some(0), Some(1)));
    assert!(evidence_within_horizon(10, Some(3), Some(7)));
    assert!(!evidence_within_horizon(10, Some(3), Some(6)));
    assert!(evidence_within_horizon(10, Some(3), None));
}
#[test]
fn decode_and_validate_evidence_rejects_structurally_invalid_payload() {
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let keypair = checked_consensus_bls_keypair(0x85);
    let state = test_state_with_peer(PeerId::new(keypair.public_key().clone()));
    let mode_tag = iroha_core::sumeragi::consensus::PERMISSIONED_TAG;
    let vote = make_vote(&chain_id, mode_tag, &keypair, 42, 7, 0xAB);
    let forged = Evidence {
        kind: EvidenceKind::DoublePrepare,
        payload: EvidencePayload::DoubleVote {
            v1: vote.clone(),
            v2: vote,
        },
    };
    let encoded = hex::encode(norito::to_bytes(&forged).unwrap());
    let err = decode_and_validate_evidence(&encoded, &state, &chain_id).unwrap_err();
    assert!(matches!(
        err,
        Error::AppQueryValidation {
            code: "invalid_consensus_evidence",
            message,
        } if message.contains("invalid consensus evidence")
    ));
}
#[test]
fn decode_and_validate_evidence_accepts_valid_payload() {
    let _guard = MODE_TAG_GUARD.lock().unwrap();
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let keypair = checked_consensus_bls_keypair(0x86);
    let state = test_state_with_peer(PeerId::new(keypair.public_key().clone()));
    let (prev_mode, prev_staged, prev_activation, _) = iroha_core::sumeragi::status::mode_tags();
    iroha_core::sumeragi::status::set_mode_tags(
        iroha_core::sumeragi::consensus::PERMISSIONED_TAG,
        None,
        None,
    );
    let ev = sample_evidence(&chain_id, &keypair);
    let encoded = hex::encode(norito::to_bytes(&ev).unwrap());
    let decoded = decode_and_validate_evidence(&encoded, &state, &chain_id).unwrap();
    assert_eq!(decoded.kind, EvidenceKind::DoublePrepare);
    iroha_core::sumeragi::status::set_mode_tags(
        &prev_mode,
        prev_staged.as_deref(),
        prev_activation,
    );
}
#[test]
fn decode_and_validate_evidence_rejects_mismatched_mode_tag() {
    let _guard = MODE_TAG_GUARD.lock().unwrap();
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let keypair = checked_consensus_bls_keypair(0x87);
    let state = test_state_with_peer(PeerId::new(keypair.public_key().clone()));
    let (prev_mode, prev_staged, prev_activation, _) = iroha_core::sumeragi::status::mode_tags();
    iroha_core::sumeragi::status::set_mode_tags(
        iroha_core::sumeragi::consensus::PERMISSIONED_TAG,
        None,
        None,
    );
    let mode_tag = iroha_core::sumeragi::consensus::NPOS_TAG;
    let v1 = make_vote(&chain_id, mode_tag, &keypair, 10, 3, 0x11);
    let v2 = make_vote(&chain_id, mode_tag, &keypair, 10, 3, 0x22);
    let ev = Evidence {
        kind: EvidenceKind::DoublePrepare,
        payload: EvidencePayload::DoubleVote { v1, v2 },
    };
    let encoded = hex::encode(norito::to_bytes(&ev).unwrap());
    let err = decode_and_validate_evidence(&encoded, &state, &chain_id).unwrap_err();
    assert!(matches!(
        err,
        Error::AppQueryValidation {
            code: "invalid_consensus_evidence",
            message,
        } if message.contains("invalid consensus evidence")
    ));
    iroha_core::sumeragi::status::set_mode_tags(
        &prev_mode,
        prev_staged.as_deref(),
        prev_activation,
    );
}
#[derive(Clone, Copy)]
enum EvidenceSeedCase {
    SubjectHeight,
    Permissioned,
    UnknownMode,
}
impl EvidenceSeedCase {
    fn key_seeds(self) -> (u8, u8) {
        match self {
            Self::SubjectHeight => (0x88, 0x89),
            Self::Permissioned => (0x8A, 0x8B),
            Self::UnknownMode => (0x8C, 0x8D),
        }
    }
    fn active_mode_tag(self) -> &'static str {
        match self {
            Self::SubjectHeight => iroha_core::sumeragi::consensus::NPOS_TAG,
            Self::Permissioned => iroha_core::sumeragi::consensus::PERMISSIONED_TAG,
            Self::UnknownMode => "",
        }
    }
    fn vote_mode_tag(self) -> &'static str {
        match self {
            Self::SubjectHeight => iroha_core::sumeragi::consensus::NPOS_TAG,
            Self::Permissioned | Self::UnknownMode => {
                iroha_core::sumeragi::consensus::PERMISSIONED_TAG
            }
        }
    }
}
fn vrf_epoch_record(epoch: u64, seed: [u8; 32]) -> VrfEpochRecord {
    VrfEpochRecord {
        epoch,
        seed,
        epoch_length: 1,
        commit_deadline_offset: 0,
        reveal_deadline_offset: 0,
        roster_len: 2,
        finalized: false,
        updated_at_height: epoch,
        participants: Vec::new(),
        late_reveals: Vec::new(),
        committed_no_reveal: Vec::new(),
        no_participation: Vec::new(),
        penalties_applied: false,
        penalties_applied_at_height: None,
        validator_election: None,
    }
}
fn evidence_state(
    peer0: PeerId,
    peer1: PeerId,
    epoch_seeds: [[u8; 32]; 2],
) -> iroha_core::state::State {
    let world = iroha_core::state::World::default();
    {
        let mut block = world.block();
        let parameters = SumeragiNposParameters {
            epoch_length_blocks: nonzero_ext::nonzero!(1_u64),
            ..SumeragiNposParameters::default()
        };
        block.parameters.get_mut().custom.insert(
            SumeragiNposParameters::parameter_id(),
            parameters.into_custom_parameter(),
        );
        for (epoch, seed) in [(0_u64, epoch_seeds[0]), (1, epoch_seeds[1])] {
            block
                .vrf_epochs_mut_for_testing()
                .insert(epoch, vrf_epoch_record(epoch, seed));
        }
        block.commit();
    }
    let state = iroha_core::state::State::new_for_testing(
        world,
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    {
        let mut block = state.commit_topology.block();
        block.push(peer0);
        block.push(peer1);
        block.commit();
    }
    state
}
fn assert_evidence_seed_case(case: EvidenceSeedCase) {
    let _guard = MODE_TAG_GUARD.lock().unwrap();
    let chain_id: ChainId = "torii-evidence".parse().unwrap();
    let (prev_mode, prev_staged, prev_activation, _) = iroha_core::sumeragi::status::mode_tags();
    iroha_core::sumeragi::status::set_mode_tags(case.active_mode_tag(), None, None);
    let (key_seed0, key_seed1) = case.key_seeds();
    let keypair0 = checked_consensus_bls_keypair(key_seed0);
    let keypair1 = checked_consensus_bls_keypair(key_seed1);
    let peer0 = PeerId::new(keypair0.public_key().clone());
    let peer1 = PeerId::new(keypair1.public_key().clone());
    let mut peer_list = vec![peer0.clone(), peer1.clone()];
    peer_list.sort();
    let topology = iroha_core::sumeragi::network_topology::Topology::new(peer_list.clone());
    let height = 1_u64;
    let view = 0_u64;
    let (epoch_seeds, signer_peer) = match case {
        EvidenceSeedCase::SubjectHeight => {
            let epoch0 = [0_u8; 32];
            let leader0 = topology.leader_index_prf(epoch0, height, view);
            let mut epoch1 = None;
            for byte in 1_u8..=u8::MAX {
                let candidate = [byte; 32];
                if topology.leader_index_prf(candidate, height, view) != leader0 {
                    epoch1 = Some(candidate);
                    break;
                }
            }
            let epoch1 = epoch1.unwrap();
            assert_ne!(leader0, topology.leader_index_prf(epoch1, height, view));
            ([epoch0, epoch1], peer_list[leader0].clone())
        }
        EvidenceSeedCase::Permissioned | EvidenceSeedCase::UnknownMode => {
            let canonical_leader = topology.as_ref().first().unwrap();
            let mut selected = None;
            for byte in 0_u8..=u8::MAX {
                let seed = [byte; 32];
                let mut rotated = topology.clone();
                rotated.shuffle_prf(seed, height);
                rotated.nth_rotation(view);
                let leader = rotated.as_ref().first().unwrap();
                if leader != canonical_leader {
                    selected = Some((seed, leader.clone()));
                    break;
                }
            }
            let (seed, signer_peer) = selected.unwrap();
            ([seed, [0_u8; 32]], signer_peer)
        }
    };
    let signer_keypair = if signer_peer == peer0 {
        &keypair0
    } else {
        &keypair1
    };
    let state = evidence_state(peer0, peer1, epoch_seeds);
    let mut vote1 = make_vote(
        &chain_id,
        case.vote_mode_tag(),
        signer_keypair,
        height,
        view,
        0x11,
    );
    vote1.signer = 0;
    let mut vote2 = make_vote(
        &chain_id,
        case.vote_mode_tag(),
        signer_keypair,
        height,
        view,
        0x22,
    );
    vote2.signer = 0;
    let evidence = Evidence {
        kind: EvidenceKind::DoublePrepare,
        payload: EvidencePayload::DoubleVote {
            v1: vote1,
            v2: vote2,
        },
    };
    let encoded = hex::encode(norito::to_bytes(&evidence).unwrap());
    let decoded = decode_and_validate_evidence(&encoded, &state, &chain_id).unwrap();
    assert_eq!(decoded.kind, EvidenceKind::DoublePrepare);
    iroha_core::sumeragi::status::set_mode_tags(
        &prev_mode,
        prev_staged.as_deref(),
        prev_activation,
    );
}
#[test]
fn decode_and_validate_evidence_uses_the_mode_specific_seed() {
    for case in [
        EvidenceSeedCase::SubjectHeight,
        EvidenceSeedCase::Permissioned,
        EvidenceSeedCase::UnknownMode,
    ] {
        assert_evidence_seed_case(case);
    }
}

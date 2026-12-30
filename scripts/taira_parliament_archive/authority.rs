//! Offline inspection of the archived Parliament admission inputs.
use super::*;

fn sessions(windows: &BTreeMap<u64, archive::Window>) -> BTreeSet<[u8; 32]> {
    let ids: BTreeSet<_> = windows
        .values()
        .map(|w| w.pulse.as_ref().unwrap().session_id)
        .collect();
    assert!((1..=2).contains(&ids.len()));
    ids
}

use iroha_allocation::AllocationBudget;
use iroha_core::beacon::{
    FinalizedGlobalThresholdBeaconKeySessionRecordV1 as KeyRecord,
    RetainedFinalizedGlobalThresholdBeaconSessionV1 as ActiveRecord,
    verify_finalized_global_threshold_beacon_pulse_v1,
};
use iroha_primitives::numeric::Quantity;

const AUTHORITY_SHA: &str = "b230b93b344625c68b2291915fcc31968efff16fb79863b0a1f341993cf6d5d7";
const BLOCK: &str = "00a7e0718e9e806779310d3d4457d75b3b384ccd307df29246102b67804fc5bb";
const EXECUTED: &str = "dcaed560b720f49f32c426812f0f88ab644e81f22104bb7bd5142a3fb91e46f9";
const SCHEMA: &str = "98ffd4857dce82ba4ee9b6b9e5e4a36c9c56a0910e4a745032b7bb4ac6dd6092";
fn receipt(
    path: &Path,
    windows: &BTreeMap<u64, archive::Window>,
    cuts: &finality::Cuts,
) -> (Quantity, KeyRecord) {
    let raw = read_file(path, 43185);
    assert_eq!(hash(&raw), AUTHORITY_SHA);
    let proof: KeyedStateRowsV1 =
        norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))
            .unwrap();
    assert!(norito::encode_canonical(&proof).unwrap() == raw);
    assert_eq!(proof.height, 22416);
    assert_eq!(hex::encode(proof.block_hash.as_ref()), BLOCK);
    assert_eq!(hex::encode(proof.schema_hash), SCHEMA);
    assert_eq!(proof.rows.len(), 2);
    let root = *cuts.root(22416);
    assert_eq!(hex::encode(root), EXECUTED);
    for row in &proof.rows {
        assert!(row.witness.verify(
            &proof.schema_hash,
            &root,
            &row.position,
            row.value.as_deref()
        ));
        assert!(
            !row.witness
                .verify(&proof.schema_hash, &root, &row.position, None)
        );
    }
    let gov = &proof.rows[0];
    assert!(gov.position.table == "state.gov" && gov.position.key.is_empty());
    // GovernanceAuthorityV1's stable 52-field V1 layout, field 4 is the
    // citizenship amount. The per-attempt sortition threshold is separate.
    let policy = archive::fields(gov.value.as_deref().unwrap());
    assert_eq!(policy.len(), 52);
    let floor: Quantity = decode_adaptive(policy[4]).expect("bond floor");
    assert!(encode_adaptive(&floor) == policy[4]);
    assert!(floor == Quantity::from(1_000_000_u64));
    let beacon = &proof.rows[1];
    assert!(beacon.position.table == "world.global_beacon_key_sessions");
    let ids = sessions(windows);
    assert_eq!(ids.len(), 1);
    let session = ids.first().unwrap();
    assert!(beacon.position.key == encode_adaptive(session));
    let stored = beacon.value.as_deref().unwrap();
    let key: KeyRecord = decode_adaptive(stored).expect("retained session");
    assert!(key.session.session_id == *session && encode_adaptive(&key) == stored);
    let budget = AllocationBudget::new(256 << 20);
    let checked = ActiveRecord::admit(&key, &budget).expect("authenticated DKG");
    checked.validate().unwrap();
    for window in windows.values() {
        let pulse = window.pulse.as_ref().unwrap();
        assert!(checked.is_active_at(pulse.height));
        assert!(pulse.finalized_chain_anchor.height.checked_add(1) == Some(pulse.height));
        let link = verify_finalized_global_threshold_beacon_pulse_v1(
            &checked.session,
            pulse,
            pulse.finalized_chain_anchor,
            &pulse.context,
        )
        .unwrap();
        assert!(
            link.pulse_id == pulse.pulse_id
                && link.seed == pulse.seed
                && link.height == pulse.height
        );
        let mut foreign = pulse.context;
        foreign.parent_result[0] ^= 1;
        assert!(
            verify_finalized_global_threshold_beacon_pulse_v1(
                &checked.session,
                pulse,
                pulse.finalized_chain_anchor,
                &foreign
            )
            .is_err()
        );
    }
    (floor, key)
}

pub fn verify(archive: &Path, proof: &Path, evidence_path: &Path, cuts: &finality::Cuts) -> Value {
    let windows = archive::windows(archive);
    let (floor, key) = receipt(proof, &windows, cuts);
    bootstrap(archive, &key);
    let rows = evidence::replies(cuts, evidence_path, "rows", 17);
    let ledger = admissions::verify(archive, &key.session.network_id, &floor, &rows, &windows);
    json!({"height":22416,"block":BLOCK,"executed_root":EXECUTED,"selection_sha256":AUTHORITY_SHA,
       "direct_history":ledger,
       "verified_draw_pulses":2,"lifecycle_quorum_verified":true,"citizenship_floor_at_22416":"1000000",
       "activation_height":(key.activated_at_height.unwrap())})
}

use iroha_data_model::{
    block::{consensus::SumeragiRootScope, decode_framed_signed_block},
    isi::consensus_keys::{ApplyThresholdKeyLifecycleCertificateV1, ThresholdKeyLifecycleActionV1},
    sumeragi_finality::{SumeragiFinalityProof, authenticated_genesis},
    transaction::Executable,
};
use iroha_model_base::peer::PeerId;

fn bootstrap(archive: &Path, key: &KeyRecord) {
    let mut previous = None;
    let mut roster = None;
    for height in 1u64..=5 {
        let raw = read_file(&archive.join(format!("{height}.norito")), 1 << 20);
        if height == 1 {
            assert_eq!(
                hash(&raw),
                "b352b7478c8e120052c29d78802dd61ffbf557cece93ff4421cc05cd31a422a0"
            );
        }
        if height == 5 {
            assert_eq!(
                hash(&raw),
                "1f32187b37b4402bffcc4f8e0c555abc889f67f6ede9d40b5e2d7b9724e4fe78"
            );
        }
        let proof: SumeragiFinalityProof =
            norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))
                .unwrap();
        assert!(proof.height() == height && proof.block_header.prev_block_hash() == previous);
        previous = Some(proof.block_header.hash());
        proof
            .decode_checked(SumeragiRootScope::Global.into())
            .expect("bootstrap block");
        let block = decode_framed_signed_block(&proof.block_wire).unwrap();
        if height == 1 {
            let genesis = authenticated_genesis(&block).expect("original signed genesis");
            assert!(genesis.network_id() == key.session.network_id);
            let (epoch, root) = genesis.into_parts();
            assert!(root == SumeragiRootScope::Global);
            assert!(
                epoch
                    .committee
                    .iter()
                    .map(|m| (m.validator.public_key(), &m.proof_of_possession))
                    .eq(proof
                        .committee
                        .iter()
                        .map(|m| (&m.public_key, &m.proof_of_possession)))
            );
            let auth = epoch.authorization;
            assert!((auth.first_height..=auth.last_height).contains(&5));
            assert!(
                auth.authority_generation == 0
                    && auth.beacon
                        == iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1::Bootstrap
            );
            assert!(
                key.session.adaptive_dkg.session.authority_generation == 0
                    && key.session.adaptive_dkg.finalized_at_height <= 5
            );
        }
        let committee: Vec<_> = proof
            .committee
            .iter()
            .map(|p| PeerId::new(p.public_key.clone()))
            .collect();
        if let Some(first) = &roster {
            assert!(&committee == first);
        } else {
            roster = Some(committee.clone());
        }
        if height != 5 {
            continue;
        }
        assert!(
            key.session.roster_hash
                == iroha_core::beacon::global_threshold_beacon_roster_hash_v1(&committee)
        );
        assert_eq!(usize::from(key.session.committee_size), committee.len());
        let mut installs = 0;
        for tx in block.external_transactions() {
            tx.verify_signature().expect("lifecycle signer");
            assert!(tx.network_id() == Some(&key.session.network_id));
            let Executable::Instructions(instructions) = tx.instructions() else {
                panic!("unexpected bootstrap call")
            };
            for i in instructions.iter() {
                let Some(input) = i
                    .as_any()
                    .downcast_ref::<ApplyThresholdKeyLifecycleCertificateV1>()
                else {
                    continue;
                };
                let certificate = &input.certificate;
                assert!(
                    certificate.action == ThresholdKeyLifecycleActionV1::FinalizeGlobalBeaconKey
                        && certificate.expected_active_session_id.is_none()
                );
                iroha_core::state::verify_threshold_key_lifecycle_certificate_v1(
                    certificate,
                    &key.session.network_id,
                    height,
                    &committee,
                )
                .unwrap();
                let mut record: KeyRecord =
                    norito::decode_canonical(&certificate.public_state).unwrap();
                assert!(norito::encode_canonical(&record).unwrap() == certificate.public_state);
                assert!(record.activated_at_height.is_none() && record.retired_at_height.is_none());
                assert!(
                    record.session.session_id == certificate.session_id
                        && record.session.transcript_hash == certificate.transcript_hash
                );
                record.activated_at_height = Some(height + 1);
                assert!(&record == key);
                let mut wrong = certificate.clone();
                wrong.effective_height = height + 1;
                assert!(
                    iroha_core::state::verify_threshold_key_lifecycle_certificate_v1(
                        &wrong,
                        &key.session.network_id,
                        height,
                        &committee
                    )
                    .is_err()
                );
                installs += 1;
            }
        }
        assert_eq!(installs, 1);
    }
}

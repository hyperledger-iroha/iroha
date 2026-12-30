//! Genuine native proof fixtures; caller-supplied results are synthetic, never executed World.
use super::{native_lanes::empty_lane, *};
use crate as model;
use crate::{parameter::system::SumeragiConsensusMode, sumeragi::epoch::ValidatorEpochContextV1};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::{KeyPair, bls_normal_pop_prove};
use iroha_sumeragi::availability::{PayloadAuthoring, PayloadBytes};
use std::num::NonZeroU64;

#[cfg(test)]
use crate::block::CommitCertificate;
#[cfg(test)]
use iroha_sumeragi::types::ChainParams;
#[cfg(test)]
use std::time::Duration;

mod chain;
use chain::FixtureSigner;
pub use chain::NativeFinalityFixture;

fn fixture_committee(validators: &[FinalityValidator]) -> (ProofCrypto, Committee) {
    ProofCrypto::new(validators).expect("genuine fixture committee")
}

/// Wrap synthetic execution data in the required inactive finality header of its block.
/// The caller still signs the resulting `X ‖ body` with the fixture's original quorum.
#[must_use]
pub fn inactive_result_for_block(
    block: &SignedBlock,
    body: ExecutionResultCommitment,
) -> CertifiedResultV1 {
    let header = SccpFinalityHeaderV1::inactive(
        *body.schedule.current.network_id.as_bytes(),
        block.header().height().get(),
        block.header().creation_time_ms,
    )
    .unwrap();
    CertifiedResultV1::new(header, body, CertifiedResultScope::NonGlobal).unwrap()
}

/// Author a genuine signed RS16 payload table for an independently selected fixture schedule.
///
/// The caller selects the complete height configuration, original allocation budget, ordered
/// proof-of-possession-verified validators and proposer key. This helper uses the production
/// authoring path; it executes no World transition and grants no deployment signing authority.
///
/// # Panics
/// Panics if the fixture committee, proposer, payload, header or budget is invalid.
#[must_use]
pub fn author_payload(
    header: CoreHeader,
    payload: &[u8],
    config: &iroha_sumeragi::types::HeightConfig,
    budget: &AllocationBudget,
    validators: &[FinalityValidator],
    proposer: &KeyPair,
) -> iroha_sumeragi::availability::AuthoredBody {
    let (crypto, committee) = fixture_committee(validators);
    assert_eq!(
        config.committee, committee,
        "independently selected committee"
    );
    let public =
        consensus_key(&PeerId::new(proposer.public_key().clone())).expect("fixture BLS proposer");
    assert_eq!(config.committee.get(header.proposer), Some(&public));
    let signer = FixtureSigner {
        public,
        key: proposer,
    };
    let mut bytes = ChargedBuffer::new(payload.len(), budget).expect("fixture payload backing");
    bytes
        .append(payload)
        .expect("exact fixture payload capacity");
    let payload = PayloadBytes::from_charged(bytes, budget)
        .unwrap_or_else(|_| panic!("fixture proposal shared owner admission"));
    let instance = header.instance;
    PayloadAuthoring::new(header, payload)
        .complete(instance, config, budget, &crypto, &signer)
        .unwrap_or_else(|(_, error)| panic!("genuine fixture availability authoring: {error:?}"))
}

mod genesis_dataspace;
pub use genesis_dataspace::*;
mod npos_capture;
pub mod taira_cut;

// The SDK and ballot captures share a signed global context. Its byte fee is
// zero, with 0.001 XOR per instruction and 0.00005 XOR per gas unit. The config
// test `native_capture_uses_the_signed_global_fee_schedule` projects these inputs
// independently. Never infer them from the expected output or a moving default.
const CAPTURE_NEXUS_AMX_CONTEXT: [u8; 32] = [
    219, 169, 225, 70, 208, 82, 201, 12, 160, 109, 0, 174, 208, 58, 86, 51, 138, 66, 190, 128, 175,
    60, 249, 158, 107, 35, 63, 89, 76, 57, 209, 51,
];

impl NativeFinalityFixture {
    /// Sign the captured global context at the specified genesis time.
    /// The genesis transaction is authored one millisecond before the block.
    ///
    /// # Panics
    /// Panics for an empty chain label or a timestamp of zero or `u64::MAX`.
    #[must_use]
    pub fn start_capture_at(chain_id: &str, genesis_time_ms: u64) -> Self {
        Self::start_with_genesis_extension_at(
            chain_id,
            genesis_time_ms,
            CAPTURE_NEXUS_AMX_CONTEXT,
            Vec::new(),
        )
    }

    #[cfg(test)]
    /// Author the permissioned SDK captures with their own global context.
    pub(crate) fn start_capture(chain_id: &str, explicit_parameters: bool) -> Self {
        Self::start_with_selected_npos_parameters(
            chain_id,
            SumeragiConsensusMode::Permissioned,
            crate::block::consensus::SumeragiRootScope::Global,
            explicit_parameters,
            crate::parameter::system::SumeragiNposParameters::default(),
            4,
            Some(CAPTURE_NEXUS_AMX_CONTEXT),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn portable_checkpoint_fixture() -> NativeFinalityFixture {
        let mut fixture = NativeFinalityFixture::start_capture("portable-native-fixture", false);
        let block = fixture.block_with_submitted_work(fixture.next_header());
        fixture.certify(block);
        fixture
    }

    #[test]
    fn native_capture_context_is_independent_of_the_default_builder() {
        let capture = portable_checkpoint_fixture();
        let default = NativeFinalityFixture::new();
        let context = |fixture: &NativeFinalityFixture| {
            authenticated_genesis(fixture.genesis())
                .unwrap()
                .metadata()
                .sumeragi_context
        };
        let recommended = crate::block::consensus::SumeragiGenesisContextParameters::recommended();
        // A portable fixture keeps its signed fee schedule even when the
        // deployment recommendation changes. Check the stored capture too.
        let signed = decode_framed_signed_block(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sumeragi/native-finality/c10-mixed/signed-genesis.nrt"
        )))
        .unwrap();
        let pinned = crate::block::consensus::SumeragiGenesisContextParameters {
            nexus_amx_context_hash: CAPTURE_NEXUS_AMX_CONTEXT,
            ..recommended
        };
        assert_eq!(
            authenticated_genesis(&signed)
                .unwrap()
                .metadata()
                .sumeragi_context,
            pinned
        );
        assert_eq!(context(&default), pinned);
        assert_eq!(context(&capture), pinned);

        // An explicit genesis context must take precedence over the fixture pin.
        let extension = NativeFinalityFixture::start_with_genesis_extension(
            "portable-native-fixture",
            recommended.nexus_amx_context_hash,
            Vec::new(),
        );
        assert_eq!(context(&extension), recommended);
    }

    #[test]
    fn pq_beacon_freeze_signs_the_original_h2_marker_and_four_height_schedule() {
        let mut fixture = NativeFinalityFixture::start_pq_beacon("pq-beacon-freeze-fixture");
        let mut verifier = fixture.verifier();
        let params = verifier.initial_chain_parameters().unwrap();
        assert_eq!(params.epoch_length_blocks, 4);
        let round = fixture.pq_beacon_round();
        assert_eq!(round.boundary(), 4);
        assert_eq!(round.keys().len(), 4);
        assert_eq!(round.quorum(), 3);
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let marker = &[0x53_u8; 48];
        let proof = fixture.certify_beacon_freeze(block, marker);
        let verified = verifier.verify(&proof).unwrap();
        assert_eq!(verified.height(), 2);
        let schedule = &verified.commitment().schedule;
        assert_eq!(schedule.current.authorization.last_height, 4);
        assert_eq!(schedule.next.params(), &params);
        assert_eq!(schedule.after_next.params(), &params);
        let mut header = verified.0.header.clone().unwrap();
        assert_eq!(header.control_witness.as_slice(), marker);
        let (crypto, _) = ProofCrypto::new(&proof.committee).unwrap();
        assert_eq!(header.hash(&crypto), verified.core_hash());
        header.control_witness = iroha_sumeragi::types::ControlWitness::empty();
        assert_ne!(header.hash(&crypto), verified.core_hash());
    }

    #[test]
    fn authored_availability_binds_actual_proposer_payload_header_and_schedule() {
        use iroha_sumeragi::availability::verify_availability;
        let fixture = NativeFinalityFixture::new();
        let certified = fixture
            .latest()
            .decode_checked(fixture.root_scope().into())
            .unwrap();
        let header = certified.header.clone().unwrap();
        let config = ScheduledConfig {
            height: header.height,
            epoch: certified
                .certified_result
                .commitment()
                .schedule
                .current
                .clone(),
            params: ChainParamsRecord::from_core(&ChainParams::default()),
        }
        .height_config()
        .unwrap();
        let payload = certified
            .block
            .canonical_resultless_proposal()
            .expect("valid original proposal")
            .encode_wire()
            .unwrap();
        let budget = AllocationBudget::new(128 * 1024 * 1024);
        let authored = author_payload(
            header,
            &payload,
            &config,
            &budget,
            &fixture.validators,
            &fixture.keys[0],
        );
        let (crypto, _) = ProofCrypto::new(&fixture.validators).unwrap();
        let header = authored.body.header();
        let frame = authored.body.availability().as_slice();
        verify_availability(header.instance, &config, header, frame, &crypto).unwrap();
        assert_eq!(authored.body.payload().as_slice(), payload);
        let mut changed = header.clone();
        changed.parent_result.0[0] ^= 1;
        assert!(verify_availability(header.instance, &config, &changed, frame, &crypto).is_err());
        let mut changed_config = config.clone();
        changed_config.epoch.id.context.0[0] ^= 1;
        assert!(
            verify_availability(header.instance, &changed_config, header, frame, &crypto).is_err()
        );
        let mut forged = frame.to_vec();
        *forged.last_mut().unwrap() ^= 1;
        assert!(verify_availability(header.instance, &config, header, &forged, &crypto).is_err());
    }

    #[test]
    fn structural_work_binds_original_signature_network_and_header_time() {
        let mut fixture = NativeFinalityFixture::start("structural-work-fixture");
        let mut header = fixture.next_header();
        header.creation_time_ms += 17;
        let block = fixture.block_with_submitted_work(header);
        assert_eq!(block.external_transactions().len(), 1);
        assert_eq!(block.execution_outputs().len(), 1);
        let transaction = block.external_transactions().next().unwrap();
        header.merkle_root =
            iroha_crypto::MerkleTree::from_iter([transaction.hash_as_entrypoint()]).root();
        assert_eq!(block.header(), header);
        assert_eq!(transaction.network_id(), Some(&fixture.network_id()));
        assert_eq!(
            transaction.creation_time(),
            Duration::from_millis(header.creation_time_ms - 1)
        );
        transaction.verify_signature().unwrap();
        let original_wire = block
            .canonical_resultless_proposal()
            .expect("valid original proposal")
            .encode_wire()
            .unwrap();
        let proof = fixture.certify(block);
        let certified = proof.decode_checked(fixture.root_scope().into()).unwrap();
        assert_eq!(
            certified
                .block
                .canonical_resultless_proposal()
                .expect("valid original proposal")
                .encode_wire()
                .unwrap(),
            original_wire
        );
        fixture.verifier().verify_retained_decision(&proof).unwrap();
    }

    #[test]
    fn active_sccp_result_uses_original_root_scope_despite_genuine_quorum() {
        use crate::block::consensus::SumeragiRootScope;
        use crate::sumeragi_finality::certified_result::{FLAG_ACTIVE, context_committee_root};
        use crate::sumeragi_finality::tests::sign_qc;

        let parent = NativeFinalityFixture::new().network_id();
        for root in [
            SumeragiRootScope::Global,
            SumeragiRootScope::Dataspace {
                parent_network_id: parent,
                dataspace_id: iroha_model_base::topology::DataSpaceId::new(17),
            },
        ] {
            let mut fixture = NativeFinalityFixture::start_with_scope("active-sccp-scope", root);
            let mut selected = fixture.verifier();
            let block = fixture.block_with_submitted_work(fixture.next_header());
            let mut proof = fixture.certify(block);
            let mut block = decode_framed_signed_block(&proof.block_wire).unwrap();
            let original = block.commit_certificate().unwrap();
            let header = original.consensus_header().to_vec();
            let availability = original.availability().to_vec();
            let mut qc: Qc = norito::decode_canonical(original.commit_qc()).unwrap();
            let certified = CertifiedResultV1::decode(
                original.result_preimage(),
                CertifiedResultScope::from(root),
            )
            .unwrap();
            let mut fields = certified.header().fields();
            fields.flags = FLAG_ACTIVE;
            fields.generation = 1;
            fields.committee_root =
                context_committee_root(&certified.commitment().schedule.current).unwrap();
            // Synthetic SCCP state with a genuine exact-quorum certificate. This does
            // not claim the test fixture executed a World transition.
            let active = CertifiedResultV1::new(
                SccpFinalityHeaderV1::from_fields(&fields).unwrap(),
                certified.into_parts().1,
                CertifiedResultScope::TairaGlobal,
            )
            .unwrap();
            qc.result = active.result().unwrap();
            sign_qc(&mut qc, &fixture.keys, &[0, 1, 2]);
            block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                header,
                norito::encode_canonical(&qc).unwrap(),
                active.preimage().unwrap(),
                availability,
            )));
            proof.block_wire = block.encode_wire().unwrap();
            assert!(
                proof
                    .decode_checked(CertifiedResultScope::TairaGlobal)
                    .is_ok()
            );
            assert!(
                proof
                    .decode_checked(CertifiedResultScope::NonGlobal)
                    .is_err()
            );
            let admitted = selected.verify(&proof);
            assert_eq!(admitted.is_ok(), root == SumeragiRootScope::Global);
            assert_eq!(selected.root_scope(), root);
        }
    }

    #[test]
    fn synthetic_witness_certification_binds_all_writes_and_rejects_foreign_height() {
        use crate::block::consensus::{ExecKv, ExecWitness};
        let mut fixture = NativeFinalityFixture::new();
        let height = fixture.latest().height() + 1;
        let state = SumeragiLaneStateCommitment::from_state(
            fixture.network_id(),
            height,
            &crate::sumeragi_lanes::SumeragiLaneState::default(),
        )
        .unwrap();
        let writes = ExecWitness {
            writes: vec![
                ExecKv {
                    key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
                    value: norito::encode_canonical(&state).unwrap(),
                },
                ExecKv {
                    key: b"synthetic-fixture-application".to_vec(),
                    value: vec![7],
                },
            ],
            ..ExecWitness::default()
        };
        let block = fixture.block_with_submitted_work(fixture.next_header());
        let proof = fixture.certify_with_witness(block.clone(), &writes);
        assert_eq!(proof.height(), height);
        fixture.verifier().verify_retained_decision(&proof).unwrap();
        let next = fixture.block_with_submitted_work(fixture.next_header());
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fixture.certify_with_witness(next, &writes)
            }))
            .is_err()
        );
        assert_eq!(fixture.latest(), &proof);
    }

    #[test]
    #[ignore = "explicit deterministic canonical checkpoint capture, not a qualification gate"]
    fn capture_native_checkpoint_fixtures() {
        let genesis = NativeFinalityFixture::start_capture("portable-native-fixture", false);
        let second = portable_checkpoint_fixture();
        assert_eq!(genesis.genesis(), second.genesis());
        assert_eq!(genesis.network_id(), second.network_id());
        let first = genesis.checkpoint();
        let second_checkpoint = second.checkpoint();
        let first_bytes = first.encode_canonical().unwrap();
        let second_bytes = second_checkpoint.encode_canonical().unwrap();
        assert_eq!(
            SumeragiFinalityCheckpoint::decode_canonical(&first_bytes).unwrap(),
            first
        );
        assert_eq!(
            SumeragiFinalityCheckpoint::decode_canonical(&second_bytes).unwrap(),
            second_checkpoint
        );
        verify_checkpoint_page(
            second.network_id(),
            &first,
            &[genesis.latest().clone(), second.latest().clone()],
            2,
            4 * 1024 * 1024,
        )
        .unwrap();
        println!("NATIVE_CHECKPOINT_CHAIN_ID={}", genesis.chain_id());
        println!("NATIVE_CHECKPOINT_NETWORK_ID={}", genesis.network_id());
        println!("NATIVE_CHECKPOINT_H1={}", hex::encode(first_bytes));
        println!("NATIVE_CHECKPOINT_H2={}", hex::encode(second_bytes));
    }

    // The SDKs consume this exact page, including its repeated H2 anchor. These fixed
    // test keys certify synthetic results and convey no authority over a live network.
    fn native_checkpoint_advance_fixtures(capture: bool) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sumeragi/native-finality");
        let mut fixture = portable_checkpoint_fixture();
        let network = fixture.network_id();
        let checkpoint = fixture.checkpoint();
        let original = std::fs::read(root.join("height-2-checkpoint.nrt")).unwrap();
        assert!(checkpoint.encode_canonical().unwrap() == original);
        let (_, anchor) = SumeragiFinalityVerifier::from_trusted_checkpoint_with_tip(
            &checkpoint,
            &network,
            fixture.chain_id(),
        )
        .unwrap();
        let mut proofs = vec![fixture.latest().clone()];
        for _ in 3..=4 {
            let block = fixture.block_with_submitted_work(fixture.next_header());
            proofs.push(fixture.certify(block));
        }
        let page =
            verify_checkpoint_page(network, &checkpoint, &proofs, 3, 16 * 1024 * 1024).unwrap();
        assert_eq!(page.tip().height(), 4);
        assert_eq!(page.checkpoint(), &fixture.checkpoint());
        let advance = root.join("advance");
        if capture {
            std::fs::create_dir_all(&advance).unwrap();
            println!("network={network} chain={}", fixture.chain_id());
            println!("anchor={}", hex::encode(anchor.context_id().as_ref()));
            println!("final={}", hex::encode(page.tip().context_id().as_ref()));
            println!("block={}", hex::encode(page.tip().header().hash().as_ref()));
        }
        let check = |name: &str, bytes: &[u8]| {
            let path = advance.join(name);
            if capture {
                std::fs::write(&path, bytes).unwrap();
            }
            assert!(
                std::fs::read(&path).unwrap() == bytes,
                "stale fixture {name}"
            );
        };
        for proof in proofs {
            let wire = norito::encode_canonical(&proof).unwrap();
            assert_eq!(
                norito::decode_canonical::<SumeragiFinalityProof>(&wire).unwrap(),
                proof
            );
            check(&format!("proof-{}.nrt", proof.height()), &wire);
        }
        check(
            "height-4-checkpoint.nrt",
            &page.checkpoint().encode_canonical().unwrap(),
        );
    }

    /// Regenerate with `cargo test --locked -p iroha_data_model --lib --features http capture_native_checkpoint_advance_fixtures -- --ignored --nocapture`.
    #[test]
    #[ignore = "explicit deterministic checkpoint page capture for the SDKs"]
    fn capture_native_checkpoint_advance_fixtures() {
        native_checkpoint_advance_fixtures(true);
    }

    #[test]
    fn tracked_native_checkpoint_advance_fixtures_match_the_certified_page() {
        native_checkpoint_advance_fixtures(false);
    }

    #[test]
    fn tracked_native_checkpoint_fixtures_are_the_current_exporter_output() {
        use sha2::{Digest as _, Sha256};
        // The tracked frames are what `capture_native_checkpoint_fixtures` prints from this
        // tree. A change to the certified result, its schedule projection or the checkpoint
        // codec makes them stale: regenerate them with that exporter in the same change
        // (`specs/first_release_history_cutover.md`, surface `execution_root`).
        let genesis = NativeFinalityFixture::start_capture("portable-native-fixture", false);
        let second = portable_checkpoint_fixture();
        let tracked: [(&str, SumeragiFinalityCheckpoint, &[u8]); 2] = [
            (
                "genesis-checkpoint.nrt",
                genesis.checkpoint(),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../fixtures/sumeragi/native-finality/genesis-checkpoint.nrt"
                )),
            ),
            (
                "height-2-checkpoint.nrt",
                second.checkpoint(),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../fixtures/sumeragi/native-finality/height-2-checkpoint.nrt"
                )),
            ),
        ];
        assert_eq!(tracked[0].1.height(), 1);
        assert_eq!(tracked[1].1.height(), 2);
        // `capture.json` records the capture that produced the tracked frames. Its identity
        // and artifact entries describe those frames and are compared here. Its `generator`
        // block (source digests, harness, logs) describes the sources of the day of the
        // capture: it says nothing about the current sources and is not compared.
        let record: norito::json::Value = norito::json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sumeragi/native-finality/capture.json"
        )))
        .unwrap();
        assert_eq!(record["chain_id"].as_str(), Some(genesis.chain_id()));
        assert_eq!(
            record["network_id"].as_str(),
            Some(genesis.network_id().to_string().as_str())
        );
        assert_eq!(genesis.network_id(), second.network_id());
        let artifacts = record["artifacts"].as_array().unwrap();
        assert_eq!(artifacts.len(), tracked.len());
        for ((name, checkpoint, bytes), artifact) in tracked.iter().zip(artifacts) {
            assert!(
                checkpoint.encode_canonical().unwrap() == *bytes,
                "fixtures/sumeragi/native-finality/{name} is not the current exporter output"
            );
            assert_eq!(
                &SumeragiFinalityCheckpoint::decode_canonical(bytes).unwrap(),
                checkpoint
            );
            assert_eq!(
                artifact["path"].as_str(),
                Some(format!("fixtures/sumeragi/native-finality/{name}").as_str())
            );
            assert_eq!(artifact["height"].as_u64(), Some(checkpoint.height()));
            assert_eq!(artifact["bytes"].as_u64(), Some(bytes.len() as u64));
            assert_eq!(
                artifact["sha256"].as_str(),
                Some(hex::encode(Sha256::digest(bytes)).as_str()),
                "capture.json does not describe the tracked {name}"
            );
        }
    }
    #[test]
    fn explicitly_selected_npos_fixture_binds_signed_epoch_policy() {
        let fixture = NativeFinalityFixture::start_with_mode(
            "native-npos-fixture",
            SumeragiConsensusMode::Npos,
        );
        let epoch = authenticated_genesis(fixture.genesis())
            .map(|genesis| genesis.into_parts().0)
            .unwrap();
        assert_eq!(epoch.mode, crate::parameter::system::ConsensusMode::Npos);
        assert_eq!(epoch.authorization.first_height, 1);
        assert!(epoch.authorization.last_height >= 3);
        assert_eq!(epoch.network_id, fixture.network_id());
        let checkpoint = fixture.checkpoint();
        SumeragiFinalityVerifier::from_trusted_checkpoint(
            &checkpoint,
            &fixture.network_id(),
            fixture.chain_id(),
        )
        .unwrap()
        .verify_retained_decision(fixture.genesis_proof())
        .unwrap();
    }

    #[test]
    fn exact_native_fixture_checkpoint_and_successor_verify() {
        let first = NativeFinalityFixture::new();
        let second = NativeFinalityFixture::new();
        assert_eq!(first.network_id(), second.network_id());
        assert_eq!(first.latest(), second.latest());
        assert_eq!(first.latest().height(), 2);
        let checkpoint = first.checkpoint();
        assert_eq!(checkpoint.height(), 2);
        let restored =
            SumeragiFinalityCheckpoint::decode_canonical(&checkpoint.encode_canonical().unwrap())
                .unwrap();
        verify_checkpoint_page(
            first.network_id(),
            &restored,
            std::slice::from_ref(first.latest()),
            4,
            4 * 1024 * 1024,
        )
        .unwrap();
        let mut changed = first.latest().clone();
        changed.committee[0].proof_of_possession[0] ^= 1;
        assert!(
            verify_checkpoint_page(
                first.network_id(),
                &restored,
                &[changed],
                4,
                4 * 1024 * 1024
            )
            .is_err()
        );
        let foreign_chain = SumeragiFinalityVerifier::from_trusted_checkpoint(
            &checkpoint,
            &first.network_id(),
            "other chain",
        );
        assert!(foreign_chain.is_err());
    }
}

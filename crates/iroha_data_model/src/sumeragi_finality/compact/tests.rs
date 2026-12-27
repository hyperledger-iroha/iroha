//! Direct native BLS and sparse epoch-authorization regression tests.

use super::*;
use crate::sumeragi_finality::test_fixtures::NativeFinalityFixture;

fn root(fixture: &NativeFinalityFixture) -> SumeragiFinalityVerifier {
    SumeragiFinalityVerifier::new(
        fixture.genesis(),
        fixture.chain_id(),
        fixture.genesis_proof().committee.clone(),
    )
    .unwrap()
}

fn certificate(
    fixture: &NativeFinalityFixture,
    proof: &SumeragiFinalityProof,
) -> SumeragiCommitCertificateV1 {
    SumeragiCommitCertificateV1::from_verified(
        &fixture.verifier().verify_retained_decision(proof).unwrap(),
    )
    .unwrap()
}

fn resign(qc: &mut Qc, signers: &[usize]) {
    let mut keys: Vec<_> = (1..=4)
        .map(|seed| {
            iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal)
        })
        .collect();
    keys.sort_by_key(|key| key.public_key().try_to_bytes().unwrap().1.to_vec());
    qc.signers = iroha_sumeragi::types::Bitmap::from_indices(
        4,
        signers.iter().map(|i| u32::try_from(*i).unwrap()),
    )
    .unwrap();
    let shares: Vec<_> = signers
        .iter()
        .map(|i| consensus::sign_preimage(keys[*i].private_key(), &qc.preimage()).unwrap())
        .collect();
    qc.agg_sig = AggregateSignature(consensus::aggregate(&shares).unwrap());
}

#[test]
fn ordinary_certificate_needs_no_intermediate_block_history() {
    let mut fixture = NativeFinalityFixture::start("compact-same-epoch");
    let selected = root(&fixture);
    for _ in 0..3 {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        fixture.certify(block);
    }
    let proof = certificate(&fixture, fixture.latest());
    let mut reader = SumeragiCommitVerifierV1::new(&selected).unwrap();
    assert_eq!(reader.network(), fixture.network_id());
    assert_eq!(reader.chain_id(), fixture.chain_id());
    let certified = reader.verify(&proof).unwrap();
    let original = fixture
        .verifier()
        .verify_retained_decision(fixture.latest())
        .unwrap();
    assert_eq!(certified.height(), 4);
    assert_eq!(certified.core_hash(), original.core_hash());
    assert_eq!(certified.execution(), original.execution());
    assert_eq!(certified.commitment(), original.commitment());
    certified
        .verify_global_scope(fixture.network_id(), fixture.chain_id())
        .unwrap();
    assert!(
        certified
            .verify_global_scope(fixture.network_id(), "foreign-chain")
            .is_err()
    );
    let genesis = fixture
        .verifier()
        .verify_retained_decision(fixture.genesis_proof())
        .unwrap();
    assert!(SumeragiCommitCertificateV1::from_verified(&genesis).is_err());
}

#[test]
fn original_certificate_codec_and_selectors_grant_no_authority() {
    let fixture = NativeFinalityFixture::new();
    let proof = certificate(&fixture, fixture.latest());
    let bytes = proof.to_canonical_bytes().unwrap();
    assert_eq!(
        SumeragiCommitCertificateV1::decode_canonical(&bytes).unwrap(),
        proof
    );
    assert_eq!(proof.height().unwrap(), fixture.latest().height());
    assert_eq!(proof.epoch_id().unwrap(), 0);
    assert!(bytes.len() <= MAX_COMMIT_CERTIFICATE_BYTES_V1);
    for malformed in [
        Vec::new(),
        bytes[..bytes.len() - 1].to_vec(),
        [bytes.as_slice(), &[0]].concat(),
        [bytes.as_slice(), bytes.as_slice()].concat(),
        vec![0; MAX_COMMIT_CERTIFICATE_BYTES_V1 + 1],
    ] {
        assert!(SumeragiCommitCertificateV1::decode_canonical(&malformed).is_err());
    }
    for mutate in [
        |value: &mut SumeragiCommitCertificateV1| value.consensus_header.push(0),
        |value: &mut SumeragiCommitCertificateV1| value.commit_qc.push(0),
        |value: &mut SumeragiCommitCertificateV1| value.result_preimage.push(0),
    ] {
        let mut changed = proof.clone();
        mutate(&mut changed);
        assert!(changed.to_canonical_bytes().is_err());
        assert!(
            SumeragiCommitCertificateV1::decode_canonical(
                &norito::encode_canonical(&changed).unwrap()
            )
            .is_err()
        );
    }
    let mut changed = proof.clone();
    changed.consensus_header.clear();
    assert!(changed.height().is_err());
    assert!(changed.epoch_id().is_err());
    let mut forged = proof;
    let mut qc: Qc = norito::decode_canonical(&forged.commit_qc).unwrap();
    qc.agg_sig.0[0] ^= 1;
    forged.commit_qc = norito::encode_canonical(&qc).unwrap();
    let data = SumeragiCommitCertificateV1::decode_canonical(&forged.to_canonical_bytes().unwrap())
        .unwrap();
    assert!(
        SumeragiCommitVerifierV1::new(&root(&fixture))
            .unwrap()
            .verify(&data)
            .is_err()
    );
}

#[test]
fn compact_restart_requests_the_exact_out_of_window_selecting_proof() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_activation_chain(4, 7);
    let mut native = root(&fixture);
    native.verify(&proofs[0]).unwrap();
    let genesis = native.export_checkpoint(&proofs[0]).unwrap();
    let mut reader = SumeragiCommitVerifierV1::new(&native).unwrap();
    reader.verify(&certificate(&fixture, &proofs[2])).unwrap();
    assert_eq!(reader.checkpoint_selection_height(5), None);
    assert_eq!(reader.checkpoint_selection_height(6), Some(3));
    assert_eq!(reader.checkpoint_selection_height(7), Some(3));
    assert_eq!(reader.checkpoint_selection_height(8), None);
    assert!(
        reader
            .checkpoint_from_proofs(&genesis, &proofs[3..6])
            .is_err()
    );
    let checkpoint = reader
        .checkpoint_from_proofs(&genesis, &proofs[2..6])
        .unwrap();
    let mut restored = SumeragiFinalityVerifier::from_trusted_checkpoint(
        &checkpoint,
        &fixture.network_id(),
        fixture.chain_id(),
    )
    .unwrap();
    restored.verify(&proofs[6]).unwrap();
}

#[test]
fn sparse_activation_requires_the_original_selection_even_after_restore() {
    let (fixture, proofs) = NativeFinalityFixture::short_npos_activation_chain(4, 7);
    let native = root(&fixture);
    let selection = certificate(&fixture, &proofs[2]);
    let activation = certificate(&fixture, &proofs[5]);
    let mut reader = SumeragiCommitVerifierV1::new(&native).unwrap();
    let checkpoint = reader.verify_epoch_boundary(&selection).unwrap();
    let mut restored =
        SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint(&checkpoint, &native).unwrap();
    assert!(restored.verify(&activation).is_err());
    assert!(restored.export_epoch_checkpoint(2).is_err());
    restored.verify(&selection).unwrap();
    restored.verify(&activation).unwrap();
    reader.verify(&activation).unwrap();
    assert_eq!(
        reader.export_epoch_checkpoint(2).unwrap(),
        restored.export_epoch_checkpoint(2).unwrap()
    );
}

#[test]
fn boundary_sync_requires_a_verified_boundary_and_is_atomic() {
    let (fixture, chain) = NativeFinalityFixture::short_npos_boundary_chain(4);
    let selected = root(&fixture);
    let mut reader = SumeragiCommitVerifierV1::new(&selected).unwrap();
    let initial = reader.export_epoch_checkpoint(0).unwrap();
    assert!(
        reader
            .verify_epoch_boundary(&certificate(&fixture, &chain[1]))
            .is_err()
    );
    assert_eq!(reader.epochs.len(), 1);
    assert_eq!(reader.export_epoch_checkpoint(0).unwrap(), initial);
    let boundary = certificate(&fixture, &chain[2]);
    let mut forged = boundary.clone();
    forged.commit_qc[0] ^= 1;
    assert!(reader.verify_epoch_boundary(&forged).is_err());
    assert!(reader.export_epoch_checkpoint(1).is_err());
    let next = reader.verify_epoch_boundary(&boundary).unwrap();
    assert_eq!(next.selected_epoch().authorization.epoch, 1);
    assert_eq!(reader.verify_epoch_boundary(&boundary).unwrap(), next);
    let decoded =
        SumeragiCommitCheckpointV1::decode_canonical(&next.encode_canonical().unwrap()).unwrap();
    let mut restarted =
        SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint(&decoded, &selected).unwrap();
    assert_eq!(
        restarted
            .verify(&certificate(&fixture, &chain[3]))
            .unwrap()
            .height(),
        4
    );
}

#[test]
fn only_incumbent_boundary_certificate_installs_successor() {
    let (fixture, chain) = NativeFinalityFixture::short_npos_boundary_chain(4);
    let selected = root(&fixture);
    let boundary = certificate(&fixture, &chain[2]);
    let successor = certificate(&fixture, &chain[3]);
    let mut reader = SumeragiCommitVerifierV1::new(&selected).unwrap();
    assert!(reader.verify(&successor).is_err());

    let mut forged = boundary.clone();
    let mut qc: Qc = norito::decode_canonical(&forged.commit_qc).unwrap();
    qc.agg_sig.0[0] ^= 1;
    forged.commit_qc = norito::encode_canonical(&qc).unwrap();
    assert!(reader.verify(&forged).is_err());
    assert!(reader.verify(&successor).is_err());

    // The B-1 block is deliberately absent. Its execution was validated by the
    // honest incumbent quorum before it signed this exact B boundary result.
    assert_eq!(reader.verify(&boundary).unwrap().height(), 3);
    assert_eq!(reader.verify(&successor).unwrap().height(), 4);

    let mut changed = successor.clone();
    let (original_x, mut result) =
        CertifiedResultV1::decode(&changed.result_preimage, CertifiedResultScope::TairaGlobal)
            .unwrap()
            .into_parts();
    result.schedule.current.leader_seed[0] ^= 1;
    if let ScheduledSlot::Ready(slot) = &mut result.schedule.next {
        slot.epoch = result.schedule.current.clone();
    }
    if let ScheduledSlot::Ready(slot) = &mut result.schedule.after_next {
        slot.epoch = result.schedule.current.clone();
    }
    changed.result_preimage = CertifiedResultV1::from_parts_unvalidated(original_x, result)
        .preimage()
        .unwrap();
    assert!(reader.verify(&changed).is_err());

    // Existing fully verified native checkpoints already convey successor authority.
    let mut checkpoint_reader = SumeragiCommitVerifierV1::new(&fixture.verifier()).unwrap();
    assert_eq!(checkpoint_reader.verify(&successor).unwrap().height(), 4);
}

#[test]
fn certificate_rejects_forged_bindings_and_non_exact_quorum() {
    let fixture = NativeFinalityFixture::new();
    let proof = certificate(&fixture, fixture.latest());
    let selected = root(&fixture);
    let check = |proof: &SumeragiCommitCertificateV1| {
        SumeragiCommitVerifierV1::new(&selected)
            .unwrap()
            .verify(proof)
    };
    check(&proof).unwrap();
    for mutate in [
        |qc: &mut Qc| qc.height += 1,
        |qc: &mut Qc| qc.result.0[0] ^= 1,
        |qc: &mut Qc| qc.instance.0[0] ^= 1,
        |qc: &mut Qc| qc.block_hash.0[0] ^= 1,
        |qc: &mut Qc| qc.agg_sig.0[0] ^= 1,
        |qc: &mut Qc| qc.kind = VoteKind::Prepare,
        |qc: &mut Qc| qc.signers = iroha_sumeragi::types::Bitmap::from_indices(4, [0, 1]).unwrap(),
        |qc: &mut Qc| {
            qc.signers = iroha_sumeragi::types::Bitmap::from_indices(4, [0, 1, 2, 3]).unwrap()
        },
    ] {
        let mut changed = proof.clone();
        let mut qc: Qc = norito::decode_canonical(&changed.commit_qc).unwrap();
        mutate(&mut qc);
        changed.commit_qc = norito::encode_canonical(&qc).unwrap();
        assert!(check(&changed).is_err());
    }
    for signers in [vec![0, 1], vec![0, 1, 2, 3]] {
        let mut changed = proof.clone();
        let mut qc: Qc = norito::decode_canonical(&changed.commit_qc).unwrap();
        resign(&mut qc, &signers);
        changed.commit_qc = norito::encode_canonical(&qc).unwrap();
        assert!(
            check(&changed).is_err(),
            "valid BLS still requires exactly n-f votes"
        );
    }
    let mut changed = proof.clone();
    changed.result_preimage.push(0);
    assert!(check(&changed).is_err());
    changed = proof.clone();
    changed.consensus_header.clear();
    assert!(changed.validate_shape().is_err());
    changed = proof.clone();
    changed.commit_qc.resize(MAX_COMMIT_QC_BYTES + 1, 0);
    assert!(changed.validate_shape().is_err());
    let foreign = NativeFinalityFixture::start("foreign-genesis");
    assert!(
        SumeragiCommitVerifierV1::new(&root(&foreign))
            .unwrap()
            .verify(&proof)
            .is_err()
    );
    let foreign_network = NativeFinalityFixture::start_with_mode(
        fixture.chain_id(),
        crate::parameter::system::SumeragiConsensusMode::Npos,
    );
    assert!(
        SumeragiCommitVerifierV1::new(&root(&foreign_network))
            .unwrap()
            .verify(&proof)
            .is_err()
    );
    let private = NativeFinalityFixture::start_with_scope(
        fixture.chain_id(),
        crate::block::consensus::SumeragiRootScope::Dataspace {
            parent_network_id: fixture.network_id(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(9),
        },
    );
    assert!(SumeragiCommitVerifierV1::new(&root(&private)).is_err());
}

#[test]
fn certificate_codec_roundtrips_data_before_native_authentication() {
    let fixture = NativeFinalityFixture::new();
    let proof = certificate(&fixture, fixture.latest());
    let bytes = proof.to_canonical_bytes().unwrap();
    let decoded = SumeragiCommitCertificateV1::decode_canonical(&bytes).unwrap();
    assert_eq!(decoded, proof);
    assert_eq!(decoded.to_canonical_bytes().unwrap(), bytes);
    assert_eq!(decoded.height().unwrap(), fixture.latest().height());
    assert_eq!(decoded.epoch_id().unwrap(), 0);
    let mut reader = SumeragiCommitVerifierV1::new(&root(&fixture)).unwrap();
    reader.verify(&decoded).unwrap();

    let mut forged = decoded;
    let mut qc: Qc = norito::decode_canonical(&forged.commit_qc).unwrap();
    qc.agg_sig.0[0] ^= 1;
    forged.commit_qc = norito::encode_canonical(&qc).unwrap();
    let data = SumeragiCommitCertificateV1::decode_canonical(&forged.to_canonical_bytes().unwrap())
        .unwrap();
    assert!(
        reader.verify(&data).is_err(),
        "canonical DATA is not authority"
    );
    for malformed in [
        Vec::new(),
        bytes[..bytes.len() - 1].to_vec(),
        [bytes.as_slice(), &[0]].concat(),
        [bytes.as_slice(), bytes.as_slice()].concat(),
        vec![0; MAX_COMMIT_CERTIFICATE_BYTES_V1 + 1],
    ] {
        assert!(SumeragiCommitCertificateV1::decode_canonical(&malformed).is_err());
    }
}

#[test]
fn certificate_codec_preserves_each_component_cap_and_inner_canonicality() {
    let fixture = NativeFinalityFixture::new();
    let proof = certificate(&fixture, fixture.latest());
    for component in 0..3 {
        for invalidity in 0..3 {
            let mut invalid = proof.clone();
            let (field, cap) = match component {
                0 => (&mut invalid.consensus_header, MAX_COMMIT_HEADER_BYTES),
                1 => (&mut invalid.commit_qc, MAX_COMMIT_QC_BYTES),
                _ => (&mut invalid.result_preimage, MAX_RESULT_PREIMAGE_BYTES),
            };
            match invalidity {
                0 => field.clear(),
                1 => field.resize(cap + 1, 0),
                _ => field.push(0),
            }
            assert!(invalid.to_canonical_bytes().is_err());
            let raw = norito::encode_canonical(&invalid).unwrap();
            assert!(SumeragiCommitCertificateV1::decode_canonical(&raw).is_err());
            if component == 0 {
                assert!(invalid.height().is_err());
                assert!(invalid.epoch_id().is_err());
            }
        }
    }

    // Check the maximum shape/framing allowance without mistaking zero DATA for originals.
    let maximum_shape = SumeragiCommitCertificateV1 {
        consensus_header: vec![0; MAX_COMMIT_HEADER_BYTES],
        commit_qc: vec![0; MAX_COMMIT_QC_BYTES],
        result_preimage: vec![0; MAX_RESULT_PREIMAGE_BYTES],
    };
    maximum_shape.validate_shape().unwrap();
    let bytes = norito::encode_canonical(&maximum_shape).unwrap();
    assert!(bytes.len() <= MAX_COMMIT_CERTIFICATE_BYTES_V1);
    assert!(maximum_shape.to_canonical_bytes().is_err());
    assert!(SumeragiCommitCertificateV1::decode_canonical(&bytes).is_err());
}

#[test]
fn epoch_boundary_helper_never_advances_on_ordinary_or_forged_data() {
    let (fixture, chain) = NativeFinalityFixture::short_npos_boundary_chain(4);
    let mut reader = SumeragiCommitVerifierV1::new(&root(&fixture)).unwrap();
    let before = reader.epochs.clone();
    assert!(
        reader
            .verify_epoch_boundary(&certificate(&fixture, &chain[1]))
            .is_err()
    );
    assert_eq!(reader.epochs, before);
    let boundary = certificate(&fixture, &chain[2]);
    let mut forged = boundary.clone();
    let mut qc: Qc = norito::decode_canonical(&forged.commit_qc).unwrap();
    qc.agg_sig.0[0] ^= 1;
    forged.commit_qc = norito::encode_canonical(&qc).unwrap();
    assert!(reader.verify_epoch_boundary(&forged).is_err());
    assert_eq!(reader.epochs, before);

    let checkpoint = reader.verify_epoch_boundary(&boundary).unwrap();
    assert_eq!(checkpoint.selected_epoch().authorization.epoch, 1);
    assert_eq!(checkpoint, reader.export_epoch_checkpoint(1).unwrap());
    assert_eq!(
        reader
            .verify(&certificate(&fixture, &chain[3]))
            .unwrap()
            .height(),
        4
    );
    let after = reader.epochs.clone();
    assert!(
        reader
            .verify_epoch_boundary(&certificate(&fixture, &chain[3]))
            .is_err()
    );
    assert_eq!(reader.epochs, after);
}

#[test]
fn full_proof_certificate_extraction_preserves_originals_and_rejects_malformed_wire() {
    let fixture = NativeFinalityFixture::new();
    assert_eq!(
        SumeragiCommitCertificateV1::from_proof(fixture.latest()).unwrap(),
        certificate(&fixture, fixture.latest())
    );
    assert!(SumeragiCommitCertificateV1::from_proof(fixture.genesis_proof()).is_err());
    let mut malformed = fixture.latest().clone();
    malformed.block_wire.push(0);
    assert!(SumeragiCommitCertificateV1::from_proof(&malformed).is_err());
}

fn genesis_checkpoint(fixture: &NativeFinalityFixture) -> SumeragiFinalityCheckpoint {
    let mut native = root(fixture);
    native.verify(fixture.genesis_proof()).unwrap();
    native.export_checkpoint(fixture.genesis_proof()).unwrap()
}

#[test]
fn compact_checkpoint_bootstraps_recent_window_without_intermediate_history() {
    let mut fixture = NativeFinalityFixture::start("compact-checkpoint-bootstrap");
    let genesis = fixture.checkpoint();
    let mut reader = SumeragiCommitVerifierV1::new(&root(&fixture)).unwrap();
    let mut proofs = vec![fixture.genesis_proof().clone()];
    for _ in 0..6 {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        proofs.push(fixture.certify(block));
        let window = &proofs[proofs.len().saturating_sub(3)..];
        let checkpoint = reader.checkpoint_from_proofs(&genesis, window).unwrap();
        assert_eq!(checkpoint, fixture.checkpoint());
        let mut restored = SumeragiFinalityVerifier::from_trusted_checkpoint(
            &checkpoint,
            &fixture.network_id(),
            fixture.chain_id(),
        )
        .unwrap();
        assert_eq!(
            restored
                .verify_retained_decision(window.last().unwrap())
                .unwrap()
                .height(),
            fixture.latest().height()
        );
        // The exported source is accepted by the unchanged contiguous successor path.
        let mut successor_fixture = fixture.clone();
        let block = successor_fixture.block_with_submitted_work(successor_fixture.next_header());
        let successor = successor_fixture.certify(block);
        restored.verify(&successor).unwrap();
    }
}

#[test]
fn compact_checkpoint_preserves_epoch_transition_and_failed_update_atomicity() {
    let (fixture, chain) = NativeFinalityFixture::short_npos_boundary_chain(4);
    let genesis = genesis_checkpoint(&fixture);
    let mut reader = SumeragiCommitVerifierV1::new(&root(&fixture)).unwrap();
    let before = reader.epochs.clone();
    let mut malformed = chain[1..].to_vec();
    malformed[2].block_wire.push(0);
    assert!(reader.checkpoint_from_proofs(&genesis, &malformed).is_err());
    assert_eq!(
        reader.epochs, before,
        "failed tip must not install the boundary"
    );
    let checkpoint = reader
        .checkpoint_from_proofs(&genesis, &chain[1..])
        .unwrap();
    assert_eq!(checkpoint, fixture.checkpoint());
    assert_eq!(reader.epochs.len(), 2);
    assert_eq!(
        reader
            .export_epoch_checkpoint(1)
            .unwrap()
            .selected_epoch()
            .authorization
            .epoch,
        1
    );
}

#[test]
fn compact_checkpoint_rejects_changed_root_window_roster_and_body() {
    let mut fixture = NativeFinalityFixture::start("compact-checkpoint-rejections");
    let genesis = fixture.checkpoint();
    let mut proofs = Vec::new();
    for _ in 0..4 {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        proofs.push(fixture.certify(block));
    }
    let window = &proofs[1..];
    let mut reader = SumeragiCommitVerifierV1::new(&root(&fixture)).unwrap();
    let before = reader.epochs.clone();
    let foreign = NativeFinalityFixture::start("foreign-compact-checkpoint");
    assert!(
        reader
            .checkpoint_from_proofs(&foreign.checkpoint(), window)
            .is_err()
    );
    assert!(
        reader
            .checkpoint_from_proofs(&fixture.checkpoint(), window)
            .is_err()
    );
    assert!(reader.checkpoint_from_proofs(&genesis, &[]).is_err());
    assert!(
        reader
            .checkpoint_from_proofs(&genesis, &window[1..])
            .is_err()
    );
    assert!(reader.checkpoint_from_proofs(&genesis, &proofs).is_err());
    for mutation in 0..4 {
        let mut changed = window.to_vec();
        match mutation {
            0 => changed.swap(0, 1),
            1 => changed[0].committee[0].proof_of_possession[0] ^= 1,
            2 => changed[0].block_wire.push(0),
            _ => changed[1].block_header = changed[0].block_header,
        }
        assert!(reader.checkpoint_from_proofs(&genesis, &changed).is_err());
        assert_eq!(reader.epochs, before);
    }
}

#[test]
fn compact_checkpoint_rejects_quorum_signed_wrong_parent_result() {
    use crate::block::CommitCertificate;
    use crate::sumeragi_finality::tests::author_payload;

    let mut fixture = NativeFinalityFixture::start("compact-checkpoint-wrong-parent");
    let genesis = fixture.checkpoint();
    let mut proofs = Vec::new();
    for _ in 0..4 {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        proofs.push(fixture.certify(block));
    }
    let mut window = proofs[1..].to_vec();
    let selected = root(&fixture);
    let mut keys: Vec<_> = (1..=4)
        .map(|seed| {
            iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal)
        })
        .collect();
    keys.sort_by_key(|key| key.public_key().try_to_bytes().unwrap().1.to_vec());
    let mut block = decode_framed_signed_block(&window[1].block_wire).unwrap();
    let original = block.commit_certificate().unwrap();
    let mut header: CoreHeader = norito::decode_canonical(original.consensus_header()).unwrap();
    header.parent_result = Hash32([9; 32]);
    let payload = block
        .canonical_resultless_proposal()
        .unwrap()
        .encode_wire()
        .unwrap();
    let authored = author_payload(header, &payload, selected.initial_epoch(), &keys);
    let header = authored.body.header();
    let mut qc: Qc = norito::decode_canonical(original.commit_qc()).unwrap();
    let (crypto, _) = ProofCrypto::new(&window[1].committee).unwrap();
    qc.block_hash = header.hash(&crypto);
    resign(&mut qc, &[0, 1, 2]);
    let result = original.result_preimage().to_vec();
    block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
        norito::encode_canonical(header).unwrap(),
        norito::encode_canonical(&qc).unwrap(),
        result,
        norito::encode_canonical(authored.body.availability()).unwrap(),
    )));
    window[1].block_wire = block.encode_wire().unwrap();
    let mut reader = SumeragiCommitVerifierV1::new(&selected).unwrap();
    reader
        .verify(&SumeragiCommitCertificateV1::from_proof(&window[1]).unwrap())
        .unwrap();
    let before = reader.epochs.clone();
    let error = reader
        .checkpoint_from_proofs(&genesis, &window)
        .unwrap_err();
    assert!(error.to_string().contains("parent/result"), "{error}");
    assert_eq!(reader.epochs, before);
}

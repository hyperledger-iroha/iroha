//! Generate native NPoS authority handoff vectors for the independent Makoto observer.
//! Pass the output directory to generate authority projection vectors. Add a second
//! argument of `activate` or `retain` to export signed history for native node replay.
//! After `activate`, optionally pass the incumbent and successor committee sizes.
//! The `rotate` history follows two consecutive activations from four seats to seven and back.

use std::{fs, path::Path};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    block::decode_framed_signed_block,
    parameter::system::ConsensusMode,
    sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorCommitteeMemberV1,
        ValidatorEpochBoundaryV1, ValidatorEpochContextV1, ValidatorEpochDecisionV1,
        ValidatorGenerationV1,
    },
    sumeragi_finality::{
        CertifiedResultScope, CertifiedResultV1, ExecutionResultCommitment, SccpFinalityHeaderV1,
        ScheduledConfig, ScheduledSlot, SumeragiFinalityBundle, SumeragiFinalityProof,
        context_committee_root, test_fixtures::NativeFinalityFixture,
    },
};
use iroha_model_base::peer::PeerId;

fn vector(dest: &Path, mut body: ExecutionResultCommitment, decision: ValidatorEpochDecisionV1) {
    let height = body.height;
    let mut current = body.schedule.current.clone();
    current.mode = ConsensusMode::Npos;
    current.authorization.last_height = height;
    let mut next = current.clone();
    next.leader_seed = [0x52; 32];
    if decision == ValidatorEpochDecisionV1::Activate {
        next.committee = (40..44u8)
            .map(|seed| {
                let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).unwrap();
                ValidatorCommitteeMemberV1 {
                    validator: PeerId::new(key.public_key().clone()),
                    proof_of_possession: iroha_crypto::bls_normal_pop_prove(key.private_key())
                        .unwrap(),
                }
            })
            .collect();
        next.committee.sort_by(|a, b| a.validator.cmp(&b.validator));
    }
    let auth = &mut next.authorization;
    auth.epoch = 1;
    auth.first_height = height + 1;
    auth.last_height = height + 10;
    auth.previous_authorization_id = current.authorization.authorization_id().unwrap();
    auth.decision = decision;
    auth.beacon = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
        session_id: [0x61; 32],
        transcript_hash: [0x62; 32],
    });
    if decision != ValidatorEpochDecisionV1::Retain {
        auth.transition_id = [0x53; 32];
    }
    if decision == ValidatorEpochDecisionV1::Activate {
        auth.authority_generation += 1;
        auth.authority_id = ValidatorGenerationV1::from_committee(
            current.network_id,
            auth.authority_generation,
            &next.committee,
        )
        .generation_id()
        .unwrap();
    }
    next.validate_successor(&current).unwrap();
    let params = *body.schedule.next.params();
    let slot = |height| {
        ScheduledSlot::Ready(ScheduledConfig {
            height,
            epoch: next.clone(),
            params,
        })
    };
    body.schedule.next = slot(height + 1);
    body.schedule.after_next = slot(height + 2);
    body.schedule.current = current.clone();
    body.schedule.boundary = Some(ValidatorEpochBoundaryV1 {
        version: 1,
        height,
        predecessor_context_id: current.context_id().unwrap(),
        selection_anchor: HashOf::from_untyped_unchecked(Hash::new(b"fixture selection anchor")),
        next: next.clone(),
        preparation: None,
    });
    let mut header = SccpFinalityHeaderV1::inactive(*current.network_id.as_bytes(), height, 42)
        .unwrap()
        .fields();
    if decision == ValidatorEpochDecisionV1::Activate {
        header.flags = 3;
        header.generation = 1;
        header.committee_root = context_committee_root(&current).unwrap();
        header.next_committee_root = context_committee_root(&next).unwrap();
        header.validity_ms = 1000;
    }
    let x = SccpFinalityHeaderV1::from_fields(&header).unwrap();
    let finality = CertifiedResultV1::new(x, body, CertifiedResultScope::TairaGlobal).unwrap();
    let bytes = finality.preimage().unwrap();
    CertifiedResultV1::decode(&bytes, CertifiedResultScope::TairaGlobal).unwrap();
    fs::create_dir_all(dest).unwrap();
    fs::write(dest.join("preimage.bin"), bytes).unwrap();
    let mut expected = Vec::from(next.context_id().unwrap());
    expected.extend_from_slice(&u32::try_from(next.committee.len()).unwrap().to_be_bytes());
    expected.extend_from_slice(&roster(&next));
    fs::write(dest.join("expected.bin"), expected).unwrap();
    let mut trusted = Vec::from(current.context_id().unwrap());
    trusted.extend_from_slice(&finality.result().unwrap().0);
    fs::write(dest.join("trusted.bin"), trusted).unwrap();
}

fn roster(epoch: &ValidatorEpochContextV1) -> Vec<u8> {
    let mut bytes = Vec::new();
    for member in &epoch.committee {
        let (algorithm, key) = member.validator.public_key().try_to_bytes().unwrap();
        assert_eq!(algorithm, Algorithm::BlsNormal);
        bytes.extend_from_slice(&u16::try_from(key.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(key.as_ref());
    }
    bytes
}

fn frame(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_le_bytes());
    out.extend_from_slice(bytes);
}

fn archive(directory: &Path, chain: &[SumeragiFinalityProof], label: &str) {
    use iroha_data_model::sumeragi_finality::{
        FinalityValidator, SumeragiFinalityVerifier, authenticated_genesis,
    };
    use iroha_sumeragi::{
        availability::RowBytes,
        message::{
            BlockHeader, PayloadChunk, PayloadManifest, Qc, SyncEntry, SyncResponse, WireMessage,
        },
        types::AggregateSignature,
    };
    let genesis = decode_framed_signed_block(&chain[0].block_wire).unwrap();
    let (epoch, _) = authenticated_genesis(&genesis).unwrap().into_parts();
    let incumbent_size = epoch.committee.len();
    let roster = |e: &ValidatorEpochContextV1| {
        e.committee
            .iter()
            .map(|v| FinalityValidator {
                public_key: v.validator.public_key().clone(),
                proof_of_possession: v.proof_of_possession.clone(),
            })
            .collect::<Vec<_>>()
    };
    let mut verifier = SumeragiFinalityVerifier::new(&genesis, label, roster(&epoch)).unwrap();
    let first = verifier
        .verify(&SumeragiFinalityProof {
            block_wire: chain[0].block_wire.clone(),
            block_header: genesis.header(),
            committee: roster(&epoch),
        })
        .unwrap();
    let committee = epoch
        .committee
        .iter()
        .map(|v| {
            let key = v.validator.public_key().try_to_bytes().unwrap().1;
            norito::json!({"key":(hex::encode(key)),"pop":(hex::encode(&v.proof_of_possession))})
        })
        .collect::<Vec<_>>();
    let layout = epoch.da_layout;
    let checkpoint = norito::json!({
        "height": 1u64,
        "block_hash": (hex::encode(first.core_hash().0)),
        "execution_result": (hex::encode(first.result().0)),
        "instance": (hex::encode(verifier.instance().0)),
        "epochs": [{
            "epoch": 0u64,
            "first": 2u64,
            "last": (epoch.authorization.last_height),
            "context": (hex::encode(epoch.context_id().unwrap())),
            "layout": {
                "chunk_size": (layout.chunk_size_bytes),
                "data_shards": (layout.data_shards),
                "parity_shards": (layout.parity_shards),
                "max_payload": (layout.max_payload_size_bytes),
                "max_chunks": (layout.max_chunk_count)
            },
            "roster": committee
        }]
    });
    fs::write(
        directory.join("checkpoint.json"),
        norito::json::to_vec(&checkpoint).unwrap(),
    )
    .unwrap();
    let dir = directory.join("archive");
    fs::create_dir_all(&dir).unwrap();
    let mut expected = Vec::new();
    let mut decision = Vec::new();
    let mut authority = epoch;
    // The first boundary retains the genesis committee during preparation.
    // Challenge the first activated height, or H4 for the retention-only case.
    let challenge_height = chain
        .iter()
        .find(|proof| proof.committee != chain[0].committee)
        .map_or(4, SumeragiFinalityProof::height);
    for proof in chain.iter().skip(1) {
        let wire = &proof.block_wire;
        let block = decode_framed_signed_block(wire).unwrap();
        let verified = verifier
            .verify(&SumeragiFinalityProof {
                block_wire: wire.to_vec(),
                block_header: block.header(),
                committee: roster(&authority),
            })
            .unwrap();
        expected.push(norito::json!({
            "height": (verified.height()),
            "epoch": (authority.authorization.epoch),
            "seats": (authority.committee.len()),
            "core_hash": (hex::encode(verified.core_hash().0)),
            "result": (hex::encode(verified.result().0))
        }));
        let cert = block.commit_certificate().unwrap();
        let header: BlockHeader = norito::decode_canonical(cert.consensus_header()).unwrap();
        let qc: Qc = norito::decode_canonical(cert.commit_qc()).unwrap();
        let mut record = Vec::new();
        if !decision.is_empty() {
            frame(&mut record, &decision);
            decision.clear();
        }
        let entry = SyncEntry {
            manifest: PayloadManifest {
                header: header.clone(),
                availability: norito::decode_canonical(cert.availability()).unwrap(),
            },
            commit_qc: qc,
        };
        let response = |entry: SyncEntry| {
            WireMessage::SyncResponse(SyncResponse {
                instance: header.instance,
                blocks: vec![entry],
            })
            .encode()
            .unwrap()
        };
        if header.height == challenge_height {
            // A full quorum from the original generation signs this exact vote.
            let mut old = (1..=u8::try_from(incumbent_size).unwrap())
                .map(|i| KeyPair::try_from_seed(vec![i; 32], Algorithm::BlsNormal).unwrap())
                .collect::<Vec<_>>();
            old.sort_by_key(|k| k.public_key().try_to_bytes().unwrap().1.to_vec());
            let quorum = iroha_sumeragi::types::quorum(old.len());
            let mut obsolete = entry.clone();
            obsolete.commit_qc.signers = iroha_sumeragi::types::Bitmap::from_indices(
                old.len(),
                0..u32::try_from(quorum).unwrap(),
            )
            .unwrap();
            let shares = old[..quorum]
                .iter()
                .map(|k| {
                    iroha_crypto::bls::consensus::sign_preimage(
                        k.private_key(),
                        &obsolete.commit_qc.preimage(),
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>();
            obsolete.commit_qc.agg_sig =
                AggregateSignature(iroha_crypto::bls::consensus::aggregate(&shares).unwrap());
            fs::write(
                directory.join("old-roster-response.nrt"),
                response(obsolete),
            )
            .unwrap();
        }
        frame(&mut record, &response(entry));
        let mut payload = Vec::new();
        block.write_resultless_proposal_wire(&mut payload).unwrap();
        let shape = layout.shape(payload.len() as u64).unwrap();
        let mut codeword = vec![0; shape.encoded_bytes()];
        let mut scratch = vec![0; shape.workspace_words()];
        shape
            .encode_into(&payload, &mut codeword, &mut scratch)
            .unwrap();
        for row in 0..shape.chunk_count() {
            let bytes =
                RowBytes::from_untrusted(codeword[shape.chunk_range(row).unwrap()].to_vec())
                    .unwrap();
            let chunk = WireMessage::PayloadChunk(PayloadChunk {
                instance: header.instance,
                height: header.height,
                block_hash: verified.core_hash(),
                index: row as u32,
                bytes,
            });
            frame(&mut record, &chunk.encode().unwrap());
        }
        record.extend_from_slice(&payload);
        fs::write(dir.join(format!("{:020}.sync", header.height)), record).unwrap();
        if let Some(boundary) = &verified.commitment().schedule.boundary {
            authority = boundary.next.clone();
            decision = cert.result_preimage().to_vec();
        }
    }
    fs::write(
        directory.join("receipts.json"),
        norito::json::to_vec(&expected).unwrap(),
    )
    .unwrap();
}

fn main() {
    let arg = std::env::args_os()
        .nth(1)
        .expect("pass the fixture output directory");
    let dest = Path::new(&arg);
    if let Some(decision) = std::env::args().nth(2) {
        let (fixture, chain) = match decision.as_str() {
            "rotate" => NativeFinalityFixture::short_npos_four_seven_four_chain(),
            "retain" => {
                NativeFinalityFixture::short_npos_boundary_chain_with_explicit_parameters(4)
            }
            "activate" => {
                let sizes = std::env::args()
                    .skip(3)
                    .map(|n| n.parse::<usize>().unwrap())
                    .collect::<Vec<_>>();
                let (old, new) = match sizes.as_slice() {
                    [] => (4, 4),
                    [old, new] => (*old, *new),
                    _ => panic!("pass both incumbent and successor sizes"),
                };
                NativeFinalityFixture::short_npos_activation_chain(old, new)
            }
            _ => panic!("expected a retain, activate or rotate fixture"),
        };
        fs::create_dir_all(dest).unwrap();
        archive(dest, &chain, fixture.chain_id());
        for proof in chain {
            let height = proof.height();
            fs::write(dest.join(format!("block-{height}.wire")), &proof.block_wire).unwrap();
            if height == 3 {
                let block = decode_framed_signed_block(&proof.block_wire).unwrap();
                fs::write(
                    dest.join("boundary.result"),
                    block.commit_certificate().unwrap().result_preimage(),
                )
                .unwrap();
                let bundle = SumeragiFinalityBundle {
                    network_id: fixture.network_id(),
                    finality_proof: proof,
                };
                fs::write(
                    dest.join("bundle-3.nrt"),
                    norito::encode_canonical(&bundle).unwrap(),
                )
                .unwrap();
            }
        }
        return;
    }
    let bytes = fs::read("fixtures/core/first_release_history/block-3.wire").unwrap();
    let block = decode_framed_signed_block(&bytes).unwrap();
    let certificate = block.commit_certificate().unwrap();
    let (_, body) = CertifiedResultV1::decode(
        certificate.result_preimage(),
        CertifiedResultScope::TairaGlobal,
    )
    .unwrap()
    .into_parts();
    for (name, decision) in [
        ("activate", ValidatorEpochDecisionV1::Activate),
        ("retain", ValidatorEpochDecisionV1::Retain),
        ("cancel", ValidatorEpochDecisionV1::RetainAndCancel),
    ] {
        vector(&dest.join(name), body.clone(), decision);
    }
}

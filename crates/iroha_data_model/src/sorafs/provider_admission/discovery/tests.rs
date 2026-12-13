//! Genuine finality certificates over explicitly synthetic provider World preimages.

use super::*;
mod account_read_tests;
mod stream_token_control_tests;
use crate::{
    sorafs::provider_admission::history::{GenesisAdmissionOriginV1, encode_history_value},
    sumeragi_finality::{
        WorldStateElementKindV1, WorldStateSnapshotEntryV1, test_fixtures::NativeFinalityFixture,
        world_state_value_hash_v1,
    },
};
use iroha_crypto::{Algorithm, KeyPair, PrivateKey, Signature};
use sorafs_manifest::{
    CouncilSignature,
    provider_admission::{
        compute_advert_body_digest, compute_envelope_authorization_digest, compute_proposal_digest,
    },
};

fn key(seed: u8) -> KeyPair {
    KeyPair::from_private_key(PrivateKey::from_bytes(Algorithm::Ed25519, &[seed; 32]).unwrap())
        .unwrap()
}
fn raw(key: &KeyPair) -> [u8; 32] {
    key.public_key().to_bytes().1.try_into().unwrap()
}
fn sign(envelope: &mut ProviderAdmissionEnvelopeV1, policy: &ProviderAdmissionCouncilPolicyV1) {
    envelope.network_id = policy.network_id;
    envelope.policy_id = policy.policy_id;
    envelope.policy_revision = policy.revision;
    envelope.policy_digest = policy.canonical_digest().unwrap();
    envelope.proposal_digest = compute_proposal_digest(&envelope.proposal).unwrap();
    envelope.advert_body_digest = compute_advert_body_digest(&envelope.advert_body).unwrap();
    envelope.council_signatures.clear();
    let signer = key(0x44);
    let digest = compute_envelope_authorization_digest(envelope).unwrap();
    envelope.council_signatures.push(CouncilSignature {
        signer: raw(&signer),
        signature: Signature::new(signer.private_key(), &digest)
            .payload()
            .to_vec(),
    });
}
fn row<K: norito::codec::Encode, V: norito::codec::Encode>(
    field: &str,
    key: &K,
    value: &V,
) -> WorldStateSnapshotEntryV1 {
    WorldStateSnapshotEntryV1 {
        field_id: field.into(),
        kind: WorldStateElementKindV1::Table,
        key_hash: Some(world_state_value_hash_v1(key).unwrap()),
        value_hash: world_state_value_hash_v1(value).unwrap(),
    }
}
fn rebuild(proof: &mut ProviderDiscoveryProofV1, provider: ProviderId) {
    let mut entries = vec![row("world.provider_owners", &provider, &proof.owner)];
    for (subject, original) in [(None, &proof.council), (Some(provider), &proof.provider)] {
        let record = AdmissionHistoryRecordV1::decode_frame(&original.head).unwrap();
        entries.push(row(
            "world.smart_contract_state",
            &admission_history_path(subject, AdmissionHistoryPathV1::Head),
            &original.head,
        ));
        entries.push(row(
            "world.smart_contract_state",
            &admission_history_path(subject, AdmissionHistoryPathV1::Revision(record.revision)),
            &original.head,
        ));
        if let Some(previous) = &original.predecessor {
            entries.push(row(
                "world.smart_contract_state",
                &admission_history_path(
                    subject,
                    AdmissionHistoryPathV1::Revision(record.revision - 1),
                ),
                previous,
            ));
        }
    }
    for frame in &proof.council_history {
        let record = AdmissionHistoryRecordV1::decode_frame(frame).unwrap();
        entries.push(row(
            "world.smart_contract_state",
            &admission_history_path(None, AdmissionHistoryPathV1::Revision(record.revision)),
            frame,
        ));
    }
    if let Some(token) = &proof.stream_token {
        use crate::sorafs::stream_token_custody::history::{
            StreamTokenCustodyControlIndexV1, head_key, height_key, record_key,
        };
        let index: StreamTokenCustodyControlIndexV1 =
            norito::decode_canonical(&token.head).unwrap();
        entries.push(row(
            "world.smart_contract_state",
            &head_key(provider),
            &token.head,
        ));
        entries.push(row(
            "world.smart_contract_state",
            &record_key(provider, index.revision),
            &token.record,
        ));
        entries.push(row(
            "world.smart_contract_state",
            &height_key(provider, index.height, index.ordinal),
            &token.head,
        ));
    }
    entries
        .sort_by(|a, b| (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash)));
    proof.world.entries = entries;
}
fn certify(
    native: &mut NativeFinalityFixture,
    proof: &ProviderDiscoveryProofV1,
) -> VerifiedSumeragiBlock {
    let mut header = native.next_header();
    header.creation_time_ms = header.creation_time_ms.max(2_000);
    let block = native.block_with_submitted_work(header);
    let cert = native.certify_with_world_root(block, proof.world.root().unwrap());
    native.verifier().verify_retained_decision(&cert).unwrap()
}
fn fixture(
    genesis: bool,
) -> (
    NativeFinalityFixture,
    ProviderDiscoveryProofV1,
    ProviderId,
    VerifiedSumeragiBlock,
) {
    let mut native = NativeFinalityFixture::start("provider-discovery-synthetic-world");
    let policy = ProviderAdmissionCouncilPolicyV1 {
        network_id: *native.network_id().as_bytes(),
        policy_id: [0xC1; 32],
        version: 1,
        revision: 1,
        predecessor_policy_digest: None,
        trusted_signers: vec![raw(&key(0x44))],
        signature_threshold: 1,
        paused: false,
    };
    let base: ProviderAdmissionEnvelopeV1 = norito::decode_from_bytes(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sorafs_manifest/provider_admission/envelope_v1.to"
    )))
    .unwrap();
    let mut envelope = ProviderAdmissionGenesisMaterialV1 {
        proposal: base.proposal,
        advert_body: base.advert_body,
        issued_at: 0,
        retention_epoch: 3600,
    }
    .project(
        policy.network_id,
        policy.policy_id,
        policy.canonical_digest().unwrap(),
    )
    .unwrap();
    if !genesis {
        sign(&mut envelope, &policy);
    }
    let provider = ProviderId::new(envelope.proposal.provider_id);
    let owner = AccountId::new(key(0x45).public_key().clone());
    let origin = genesis.then_some(GenesisAdmissionOriginV1 {
        entrypoint_index: 0,
        instruction_digest: [7; 32],
    });
    let head = |material, owner| AdmissionHistoryRecordV1 {
        network_id: policy.network_id,
        genesis_origin: origin,
        revision: 1,
        predecessor: None,
        height: if genesis { 1 } else { 2 },
        recorded_at_unix_ms: if genesis { 1 } else { 2_000 },
        owner,
        revoked: false,
        material,
    };
    let council = ProviderAdmissionHeadProofV1 {
        head: encode_history_value(&head(norito::encode_canonical(&policy).unwrap(), None))
            .unwrap(),
        predecessor: None,
    };
    let provider_head = ProviderAdmissionHeadProofV1 {
        head: encode_history_value(&head(
            norito::encode_canonical(&envelope).unwrap(),
            Some(owner.clone()),
        ))
        .unwrap(),
        predecessor: None,
    };
    let mut advert: ProviderAdvertV1 = norito::decode_from_bytes(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sorafs_manifest/provider_admission/advert_v1.to"
    )))
    .unwrap();
    advert.network_id = policy.network_id;
    advert.body = envelope.advert_body;
    advert.issued_at = 0;
    advert.expires_at = 60;
    advert.signature_strict = true;
    advert.signature.public_key = raw(&key(0x21)).to_vec();
    advert.signature.signature = Signature::new(
        key(0x21).private_key(),
        &advert.signature_payload_bytes().unwrap(),
    )
    .payload()
    .to_vec();
    let mut proof = ProviderDiscoveryProofV1 {
        world: WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"synthetic native schema"),
            entries: vec![],
        },
        council,
        council_history: Vec::new(),
        provider: provider_head,
        owner,
        advert: norito::encode_canonical(&advert).unwrap(),
        stream_token: None,
    };
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    (native, proof, provider, block)
}
fn verify(
    proof: &ProviderDiscoveryProofV1,
    provider: ProviderId,
    block: &VerifiedSumeragiBlock,
) -> Result<VerifiedProviderDiscoveryV1, FinalityError> {
    proof.verify(
        block.commitment().schedule.current.network_id,
        provider,
        proof.world.schema_hash,
        block,
        2,
    )
}

fn assert_roundtrip(proof: &ProviderDiscoveryProofV1) {
    let history: Vec<_> = proof.council_history.iter().collect();
    let borrowed = ProviderDiscoveryProofRefV1::new(
        &proof.world,
        (&proof.council.head, proof.council.predecessor.as_ref()),
        &history,
        (&proof.provider.head, proof.provider.predecessor.as_ref()),
        &proof.owner,
        &proof.advert,
        proof.stream_token.as_ref().map(|p| (&p.head, &p.record)),
    );
    let frame = norito::encode_canonical(proof).unwrap();
    assert_eq!(norito::encode_canonical(&borrowed).unwrap(), frame);
    assert_eq!(
        &ProviderDiscoveryProofV1::decode_frame(&frame).unwrap(),
        proof
    );
    let json = norito::json::to_json(proof).unwrap();
    assert_eq!(norito::json::to_json(&borrowed).unwrap(), json);
    assert_eq!(
        &norito::json::from_json::<ProviderDiscoveryProofV1>(&json).unwrap(),
        proof
    );
}

fn advance_council(
    proof: &mut ProviderDiscoveryProofV1,
    height: u64,
    change: impl FnOnce(&mut ProviderAdmissionCouncilPolicyV1),
) {
    let earlier = AdmissionHistoryRecordV1::decode_frame(&proof.council.head).unwrap();
    let old_policy: ProviderAdmissionCouncilPolicyV1 = decode_frame(&earlier.material).unwrap();
    let mut policy = ProviderAdmissionCouncilPolicyV1 {
        revision: old_policy.revision + 1,
        predecessor_policy_digest: Some(old_policy.canonical_digest().unwrap()),
        ..old_policy.clone()
    };
    change(&mut policy);
    policy.validate_successor(&old_policy).unwrap();
    let later = AdmissionHistoryRecordV1 {
        revision: policy.revision,
        predecessor: Some(earlier.canonical_digest().unwrap()),
        material: norito::encode_canonical(&policy).unwrap(),
        genesis_origin: None,
        height,
        recorded_at_unix_ms: 2_000,
        ..earlier
    };
    let previous = std::mem::replace(
        &mut proof.council.head,
        encode_history_value(&later).unwrap(),
    );
    if let Some(older) = proof.council.predecessor.replace(previous) {
        proof.council_history.insert(0, older);
    }
}

#[test]
fn council_pause_and_resume_preserve_the_original_admission_at_each_certified_cut() {
    for genesis in [false, true] {
        let (mut native, mut proof, provider, first) = fixture(genesis);
        let original = verify(&proof, provider, &first).unwrap();
        for paused in [true, false] {
            advance_council(&mut proof, native.next_header().height().get(), |policy| {
                policy.paused = paused;
            });
            rebuild(&mut proof, provider);
            let block = certify(&mut native, &proof);
            if !genesis {
                // The former head-only check rejects the original envelope
                // both during the pause and after the council resumes.
                let head = AdmissionHistoryRecordV1::decode_frame(&proof.council.head).unwrap();
                let current: ProviderAdmissionCouncilPolicyV1 =
                    decode_frame(&head.material).unwrap();
                assert!(
                    current
                        .verify_envelope_policy_claim(original.admission().envelope(), 2)
                        .is_err()
                );
            }
            let verified = verify(&proof, provider, &block)
                .expect("council pause and resume preserve this admission");
            assert_eq!(
                verified.admission().envelope(),
                original.admission().envelope()
            );
            assert_eq!(verified.admission().is_genesis_material(), genesis);
            assert_roundtrip(&proof);
        }
    }
}

#[test]
fn genesis_provider_and_claimed_council_must_share_the_same_initializer() {
    let (mut native, mut proof, provider, _) = fixture(true);
    let height = native.next_header().height().get();
    for paused in [true, false] {
        advance_council(&mut proof, height, |policy| policy.paused = paused);
    }
    let mut head = AdmissionHistoryRecordV1::decode_frame(&proof.provider.head).unwrap();
    head.genesis_origin.as_mut().unwrap().instruction_digest[0] ^= 1;
    proof.provider.head = encode_history_value(&head).unwrap();
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    assert!(verify(&proof, provider, &block).is_err());
}

#[test]
fn signed_admission_after_a_signer_change_needs_only_its_own_policy_and_successors() {
    let (mut native, mut proof, provider, _) = fixture(false);
    let height = native.next_header().height().get();
    advance_council(&mut proof, height, |policy| {
        policy.trusted_signers.push(raw(&key(0x46)));
        policy.trusted_signers.sort_unstable();
    });
    let council = AdmissionHistoryRecordV1::decode_frame(&proof.council.head).unwrap();
    let policy: ProviderAdmissionCouncilPolicyV1 = decode_frame(&council.material).unwrap();
    let mut head = AdmissionHistoryRecordV1::decode_frame(&proof.provider.head).unwrap();
    let mut envelope: ProviderAdmissionEnvelopeV1 = decode_frame(&head.material).unwrap();
    sign(&mut envelope, &policy);
    head.height = height;
    head.material = norito::encode_canonical(&envelope).unwrap();
    proof.provider.head = encode_history_value(&head).unwrap();
    for paused in [true, false] {
        advance_council(&mut proof, height, |policy| policy.paused = paused);
    }
    // Revision one predates the signed claim. Even an authentic extra row is refused.
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    assert!(verify(&proof, provider, &block).is_err());
    proof.council_history.pop().unwrap();
    let verified = verify(&proof, provider, &block).unwrap();
    assert_eq!(verified.admission().envelope(), &envelope);
}

#[test]
fn discovery_requires_the_exact_authenticated_council_history_back_to_the_claim() {
    let (mut native, mut proof, provider, _) = fixture(false);
    let height = native.next_header().height().get();
    for paused in [true, false, true] {
        advance_council(&mut proof, height, |policy| policy.paused = paused);
    }
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    verify(&proof, provider, &block).unwrap();
    assert_eq!(proof.council_history.len(), 2);
    assert_roundtrip(&proof);
    for mutation in 0..4 {
        let mut changed = proof.clone();
        match mutation {
            0 => {
                changed.council_history.pop();
            }
            1 => changed.council_history.push(proof.council.head.clone()),
            2 => changed.council_history.swap(0, 1),
            _ => changed.council_history[0] = proof.council_history[1].clone(),
        }
        assert!(
            verify(&changed, provider, &block).is_err(),
            "mutation {mutation}"
        );
    }
    // A digest-linked chain is insufficient without the row in the certified World.
    let first_revision = admission_history_path(None, AdmissionHistoryPathV1::Revision(1));
    let missing = world_state_value_hash_v1(&first_revision).unwrap();
    let count = proof.world.entries.len();
    proof
        .world
        .entries
        .retain(|row| row.key_hash != Some(missing));
    assert_eq!(proof.world.entries.len(), count - 1);
    let block = certify(&mut native, &proof);
    assert!(verify(&proof, provider, &block).is_err());
}

#[test]
fn discovery_decodes_and_verifies_a_long_pause_history_within_the_native_read_budget() {
    let (mut native, mut proof, provider, _) = fixture(false);
    let height = native.next_header().height().get();
    let mut history_bytes = 0;
    // Raw bytes count as elements. The single-sequence allowance used to cap
    // the sum of all frames, even when every individual frame was small.
    let per_sequence = PROVIDER_DISCOVERY_DECODE_LIMITS_V1.max_sequence_elements();
    for revision in 2..=PROVIDER_ADMISSION_MAX_REVISIONS_V1 {
        advance_council(&mut proof, height, |policy| {
            policy.paused = revision.is_multiple_of(2)
        });
        if let Some(frame) = proof.council_history.first() {
            history_bytes += frame.len();
        }
        if history_bytes > per_sequence {
            break;
        }
    }
    assert!(history_bytes > per_sequence);
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    let wire = norito::encode_canonical(&proof).unwrap();
    let short_budget = norito::DecodeLimits::new(
        per_sequence,
        MAX_PROVIDER_DISCOVERY_BYTES_V1,
        per_sequence,
        PROVIDER_DISCOVERY_DECODE_LIMITS_V1.max_total_allocated_bytes(),
        PROVIDER_DISCOVERY_DECODE_LIMITS_V1.max_nesting_depth(),
    );
    assert!(
        norito::decode_canonical_with_limits::<ProviderDiscoveryProofV1>(&wire, short_budget)
            .is_err()
    );
    norito::with_decode_limits_scope(PROVIDER_DISCOVERY_DECODE_LIMITS_V1, || {
        let decoded = ProviderDiscoveryProofV1::decode_frame(&wire).unwrap();
        verify(&decoded, provider, &block).unwrap();
    });
}

#[test]
fn a_later_pause_cannot_hide_a_council_signer_rotation_since_admission() {
    let (mut native, mut proof, provider, _) = fixture(false);
    let height = native.next_header().height().get();
    advance_council(&mut proof, height, |policy| {
        policy.trusted_signers = vec![raw(&key(0x46))];
    });
    advance_council(&mut proof, height, |policy| policy.paused = true);
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    assert!(verify(&proof, provider, &block).is_err());
}

#[test]
fn current_council_and_genesis_heads_verify_and_roundtrip_without_response_selected_trust() {
    for genesis in [false, true] {
        let (native, proof, provider, block) = fixture(genesis);
        let verified = verify(&proof, provider, &block).unwrap();
        assert_roundtrip(&proof);
        assert_eq!(verified.network_id(), native.network_id());
        assert_eq!(verified.height(), block.height());
        assert_eq!(verified.context_id(), block.context_id());
        assert_eq!(verified.owner(), &proof.owner);
        assert_eq!(verified.admission().provider_id(), provider.as_bytes());
        verified.advert().verify_signature().unwrap();
        assert_eq!(verified.admission().is_genesis_material(), genesis);
        let record = AdmissionHistoryRecordV1::decode_frame(&proof.provider.head).unwrap();
        assert_eq!(
            norito::json::from_json::<AdmissionHistoryRecordV1>(
                &norito::json::to_json(&record).unwrap()
            )
            .unwrap(),
            record
        );
    }
}

#[test]
fn authenticated_cut_rejects_wrong_network_schema_provider_and_changed_preimages() {
    let (_, proof, provider, block) = fixture(false);
    let other = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"independently selected foreign genesis"),
    ));
    assert!(
        proof
            .verify(other, provider, proof.world.schema_hash, &block, 2)
            .is_err()
    );
    assert!(
        proof
            .verify(
                block.commitment().schedule.current.network_id,
                provider,
                Hash::new(b"foreign schema"),
                &block,
                2
            )
            .is_err()
    );
    assert!(verify(&proof, ProviderId::new([9; 32]), &block).is_err());
    for mutation in 0..5 {
        let mut changed = proof.clone();
        match mutation {
            0 => changed.owner = AccountId::new(key(9).public_key().clone()),
            1 => changed.provider.head[60] ^= 1,
            2 => changed.council.head[60] ^= 1,
            3 => changed.world.entries.pop().map(|_| ()).unwrap(),
            _ => changed.advert[80] ^= 1,
        }
        assert!(
            verify(&changed, provider, &block).is_err(),
            "mutation {mutation}"
        );
    }
}

#[test]
fn certified_revocation_substituted_policy_owner_change_and_expiry_refuse_discovery() {
    for mutation in 0..4 {
        let (mut native, mut proof, provider, _) = fixture(false);
        match mutation {
            0 => {
                let mut head =
                    AdmissionHistoryRecordV1::decode_frame(&proof.provider.head).unwrap();
                head.revoked = true;
                proof.provider.head = encode_history_value(&head).unwrap();
            }
            1 => {
                let mut head = AdmissionHistoryRecordV1::decode_frame(&proof.council.head).unwrap();
                let mut policy: ProviderAdmissionCouncilPolicyV1 =
                    decode_frame(&head.material).unwrap();
                // An in-place substitution at the claimed revision changes the signed digest.
                policy.trusted_signers = vec![raw(&key(0x46))];
                head.material = norito::encode_canonical(&policy).unwrap();
                proof.council.head = encode_history_value(&head).unwrap();
            }
            2 => proof.owner = AccountId::new(key(9).public_key().clone()),
            _ => {}
        }
        rebuild(&mut proof, provider);
        let block = certify(&mut native, &proof);
        let now = if mutation == 3 { 3600 } else { 2 };
        assert!(
            proof
                .verify(
                    native.network_id(),
                    provider,
                    proof.world.schema_hash,
                    &block,
                    now
                )
                .is_err()
        );
    }
}

#[test]
fn missing_predecessor_and_certified_future_history_cannot_be_presented_as_current_head() {
    let (mut native, mut proof, provider, _) = fixture(false);
    let mut head = AdmissionHistoryRecordV1::decode_frame(&proof.provider.head).unwrap();
    head.revision = 2;
    head.predecessor = Some(head.canonical_digest().unwrap());
    proof.provider.head = encode_history_value(&head).unwrap();
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    assert!(verify(&proof, provider, &block).is_err());
    let (mut native, mut proof, provider, _) = fixture(false);
    proof.world.entries.push(row(
        "world.smart_contract_state",
        &admission_history_path(Some(provider), AdmissionHistoryPathV1::Revision(2)),
        &vec![1_u8],
    ));
    proof
        .world
        .entries
        .sort_by(|a, b| (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash)));
    let block = certify(&mut native, &proof);
    assert!(verify(&proof, provider, &block).is_err());
}

#[test]
fn exact_native_renewal_predecessor_and_borrowed_optional_frame_are_authenticated() {
    let (mut native, mut proof, provider, _) = fixture(false);
    let previous = AdmissionHistoryRecordV1::decode_frame(&proof.provider.head).unwrap();
    let previous_envelope: ProviderAdmissionEnvelopeV1 = decode_frame(&previous.material).unwrap();
    let council = AdmissionHistoryRecordV1::decode_frame(&proof.council.head).unwrap();
    let policy: ProviderAdmissionCouncilPolicyV1 = decode_frame(&council.material).unwrap();
    let mut envelope = previous_envelope.clone();
    envelope.admission_revision = 2;
    envelope.expected_current_event_digest =
        Some(compute_envelope_digest(&previous_envelope).unwrap());
    sign(&mut envelope, &policy);
    let mut next = previous.clone();
    next.revision = 2;
    next.height = 3;
    next.predecessor = Some(previous.canonical_digest().unwrap());
    next.material = norito::encode_canonical(&envelope).unwrap();
    proof.provider.predecessor = Some(std::mem::replace(
        &mut proof.provider.head,
        encode_history_value(&next).unwrap(),
    ));
    rebuild(&mut proof, provider);
    let block = certify(&mut native, &proof);
    assert_eq!(
        verify(&proof, provider, &block)
            .unwrap()
            .admission()
            .envelope()
            .admission_revision,
        2
    );
    assert_roundtrip(&proof);
    let mut changed = proof.clone();
    changed.provider.predecessor.as_mut().unwrap()[70] ^= 1;
    assert!(verify(&changed, provider, &block).is_err());
}

#[test]
fn history_paths_and_finite_encoder_preserve_native_ownership_and_full_width_revisions() {
    let provider = ProviderId::new([0xab; 32]);
    assert_eq!(
        admission_history_path(Some(provider), AdmissionHistoryPathV1::Revision(u64::MAX))
            .to_string(),
        format!(
            "sorafs/provider_admission/{}/history/{}",
            hex::encode(provider.as_bytes()),
            u64::MAX
        )
    );
    let suffixes = [
        AdmissionHistoryPathV1::Head,
        AdmissionHistoryPathV1::Revision(1),
        AdmissionHistoryPathV1::ProviderCount,
        AdmissionHistoryPathV1::HistoryBytes,
        AdmissionHistoryPathV1::RevocationBytes,
    ];
    let paths: std::collections::BTreeSet<_> = suffixes
        .into_iter()
        .map(|suffix| admission_history_path(None, suffix))
        .collect();
    assert_eq!(paths.len(), 5);
    assert!(
        encode_history_value(&vec![
            0_u8;
            super::super::history::MAX_ADMISSION_HISTORY_BYTES_V1
        ])
        .is_err()
    );
}

#[test]
fn canonical_readers_reject_trailing_frames_and_oversized_inputs() {
    let (_, proof, _, _) = fixture(false);
    let mut oversized_history = proof.clone();
    oversized_history.council_history = vec![Vec::new(); MAX_COUNCIL_HISTORY_FRAMES + 1];
    let oversized_history = norito::encode_canonical(&oversized_history).unwrap();
    assert!(ProviderDiscoveryProofV1::decode_frame(&oversized_history).is_err());
    let mut wire = norito::encode_canonical(&proof).unwrap();
    wire.push(0);
    assert!(ProviderDiscoveryProofV1::decode_frame(&wire).is_err());
    assert!(
        ProviderDiscoveryProofV1::decode_frame(&vec![0; MAX_PROVIDER_DISCOVERY_BYTES_V1 + 1])
            .is_err()
    );
    assert!(
        AdmissionHistoryRecordV1::decode_frame(&vec![
            0;
            super::super::history::MAX_ADMISSION_HISTORY_BYTES_V1
                + 1
        ])
        .is_err()
    );
}

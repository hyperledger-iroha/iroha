//! Native evidence framing, canonical pair order and required historical attribution.

use iroha_allocation::{AllocationBudget, AllocationRefusal};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::block::consensus::{
    Evidence, EvidenceAttribution, EvidenceFrameError, EvidenceOffender, EvidencePenaltyStatus,
    EvidenceRecord, RecordedEvidenceV1,
};
use iroha_data_model::consensus::{
    NposConsensusEffects, NposEvidenceAdmissions, NposPenaltyActions,
};
use iroha_model_base::peer::PeerId;
use iroha_sumeragi::{
    message::{CodecError, Evidence as NativeEvidence, MAX_EVIDENCE_FRAME_BYTES, Vote, VoteKind},
    types::{EpochId, Hash32, SIGNATURE_LEN, Signature},
};
use norito::codec::{DecodeAll, Encode};

fn native() -> NativeEvidence {
    let first = Vote {
        kind: VoteKind::Prepare,
        instance: Hash32([1; 32]),
        epoch: EpochId {
            epoch: 7,
            context: Hash32([2; 32]),
        },
        height: 12,
        view: 3,
        block_hash: Hash32([3; 32]),
        result: Hash32([4; 32]),
        signer: 2,
        sig: Signature([5; SIGNATURE_LEN]),
    };
    let mut second = first.clone();
    second.block_hash = Hash32([6; 32]);
    NativeEvidence::VoteEquivocation(first, second)
}
fn record() -> EvidenceRecord {
    let key = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).expect("fixture key");
    EvidenceRecord {
        evidence: RecordedEvidenceV1::Native(
            Evidence::from_native(&native()).expect("bounded original frame"),
        ),
        attribution: EvidenceAttribution {
            scope: iroha_data_model::block::consensus::EvidenceScope::Root,
            instance: [1; 32],
            height: 12,
            epoch: 7,
            context_id: [2; 32],
            authority_generation: [8; 32],
            offenders: vec![EvidenceOffender {
                lane_stake: None,
                signer: 2,
                peer_id: PeerId::from(key.public_key().clone()),
            }],
            safety_violation: false,
        },
        recorded_at_height: 13,
        recorded_at_view: 1,
        recorded_at_ms: 1234,
        penalty_status: EvidencePenaltyStatus::Pending,
    }
}
#[test]
fn native_pair_constructor_is_order_independent_and_wire_is_strict() {
    let evidence = Evidence::from_native(&native()).unwrap();
    let NativeEvidence::VoteEquivocation(first, second) = evidence.decode_native().unwrap() else {
        panic!("vote pair")
    };
    let reversed = NativeEvidence::VoteEquivocation(second, first);
    assert_eq!(Evidence::from_native(&reversed).unwrap(), evidence);
    let invalid = Evidence {
        native: reversed.encode().unwrap(),
    };
    assert!(invalid.decode_native().is_err());
    assert!(Evidence::decode_all(&mut invalid.encode().as_slice()).is_err());
    assert!(norito::json::from_str::<Evidence>(&norito::json::to_json(&invalid).unwrap()).is_err());
    assert_eq!(evidence.native_frame(), evidence.native.as_slice());
}

#[test]
fn native_pair_comparison_funds_both_exact_outputs_and_preserves_wire_order() {
    let proof = Evidence::from_native(&native()).unwrap();
    let ordered = proof.decode_native().unwrap();
    let NativeEvidence::VoteEquivocation(first, second) = &ordered else {
        panic!("vote pair")
    };
    let reversed = NativeEvidence::VoteEquivocation(second.clone(), first.clone());
    let left = norito::canonical_frame_len(first).unwrap();
    let right = norito::canonical_frame_len(second).unwrap();
    let pool = AllocationBudget::new(left + right);
    let blocker = pool.try_reserve_bytes(right + 1).unwrap();
    for failure in [
        Evidence::from_native_in(&ordered, &pool).unwrap_err(),
        Evidence::decode_native_frame_in(proof.native_frame(), &pool).unwrap_err(),
    ] {
        assert!(
            matches!(failure, EvidenceFrameError::Admission(AllocationRefusal::Capacity {
            requested_bytes, reserved_bytes, release, ..
        }) if requested_bytes == left && reserved_bytes == right + 1 && pool.is_source_of(&release))
        );
        assert_eq!(pool.reserved_bytes(), right + 1);
    }
    drop(blocker);
    let blocker = pool.try_reserve_bytes(1).unwrap();
    for failure in [
        Evidence::from_native_in(&ordered, &pool).unwrap_err(),
        Evidence::decode_native_frame_in(proof.native_frame(), &pool).unwrap_err(),
    ] {
        assert!(
            matches!(failure, EvidenceFrameError::Admission(AllocationRefusal::Capacity {
            requested_bytes, reserved_bytes, release, ..
        }) if requested_bytes == right && reserved_bytes == left + 1 && pool.is_source_of(&release))
        );
        assert_eq!(pool.reserved_bytes(), 1);
    }
    drop(blocker);
    let frame = Evidence::from_native_in(&reversed, &pool).unwrap();
    assert_eq!(frame.as_slice(), proof.native_frame());
    assert_eq!(pool.reserved_bytes(), proof.native_frame().len());
    drop(frame);
    assert_eq!(
        Evidence::decode_native_frame_in(proof.native_frame(), &pool).unwrap(),
        ordered
    );
    assert!(matches!(
        Evidence::decode_native_frame_in(&reversed.encode().unwrap(), &pool),
        Err(EvidenceFrameError::Codec(CodecError::Norito(_)))
    ));
    assert_eq!(pool.peak_reserved_bytes(), left + right);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn single_observation_funds_the_exact_final_wire_and_refunds_on_drop() {
    use iroha_sumeragi::message::Defect;

    let native = NativeEvidence::InvalidProposal {
        proposal: Box::new(proposal(3)),
        defect: Defect::MissingParentQc,
    };
    let original = native.encode().unwrap();
    let size = original.len();
    let pool = AllocationBudget::new(size);
    let other = AllocationBudget::new(size);
    let occupied = pool.try_reserve_bytes(1).unwrap();
    assert!(matches!(
        Evidence::from_native_in(&native, &pool),
        Err(EvidenceFrameError::Admission(AllocationRefusal::Capacity {
            requested_bytes, reserved_bytes: 1, release, ..
        })) if requested_bytes == size && pool.is_source_of(&release)
    ));
    assert_eq!(pool.reserved_bytes(), 1);
    drop(occupied);

    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, size - 1, 64);
    let refused =
        norito::with_decode_limits_scope(limits, || Evidence::from_native_in(&native, &pool));
    assert!(matches!(
        refused,
        Err(EvidenceFrameError::Codec(CodecError::Resource(original)))
            if original.resource_error() == (norito::core::DecodeResourceError::TotalAllocationExceeded {
                attempted: size as u64, limit: (size - 1) as u64
            })
    ));
    assert_eq!(pool.reserved_bytes(), 0);
    assert_eq!(pool.peak_reserved_bytes(), 1);
    let frame = Evidence::from_native_in(&native, &pool).unwrap();
    assert!(frame.belongs_to(&pool));
    assert!(!frame.belongs_to(&other));
    assert_eq!(frame.as_slice(), original);
    assert_eq!(pool.reserved_bytes(), size);
    assert_eq!(pool.peak_reserved_bytes(), size);
    let address = frame.as_slice().as_ptr();
    let moved = frame;
    assert_eq!(moved.as_slice().as_ptr(), address);
    assert_eq!(
        Evidence::decode_native_frame(moved.as_slice()).unwrap(),
        native
    );
    assert!(format!("{moved:?}").contains(&format!("bytes: {size}")));
    drop(moved);
    assert_eq!(pool.reserved_bytes(), 0);
}

fn proposal(byte: u8) -> iroha_sumeragi::message::Proposal {
    use iroha_sumeragi::{
        message::{BlockHeader, Proposal},
        types::ControlWitness,
    };

    let NativeEvidence::VoteEquivocation(vote, _) = native() else {
        unreachable!()
    };
    Proposal {
        instance: vote.instance,
        height: vote.height,
        view: 0,
        header: BlockHeader {
            instance: vote.instance,
            epoch: vote.epoch,
            height: vote.height,
            origin_view: 0,
            parent_hash: Hash32([7; 32]),
            parent_result: Hash32([8; 32]),
            payload_hash: Hash32([byte; 32]),
            availability_digest: Hash32([10; 32]),
            payload_len: 1,
            proposer: vote.signer,
            skipped_leaders: Vec::new(),
            control_witness: ControlWitness::empty(),
        },
        exclusion: None,
        justify: None,
        parent_qc: None,
        sig: vote.sig,
    }
}

#[test]
fn nested_pairs_preserve_each_exact_canonical_wire_in_both_orders() {
    use iroha_sumeragi::{
        message::{Qc, TimeoutVote},
        types::{AggregateSignature, Bitmap},
    };

    let NativeEvidence::VoteEquivocation(first, second) = native() else {
        unreachable!()
    };
    let qc = |vote: &Vote| Qc {
        kind: vote.kind,
        instance: vote.instance,
        epoch: vote.epoch,
        height: vote.height,
        view: vote.view,
        block_hash: vote.block_hash,
        result: vote.result,
        signers: Bitmap::from_indices(4, [1, 2, 3]).unwrap(),
        agg_sig: AggregateSignature([17; SIGNATURE_LEN]),
    };
    let timeout = |high_pqc| {
        Box::new(TimeoutVote {
            instance: first.instance,
            epoch: first.epoch,
            height: first.height,
            view: first.view,
            high_pqc,
            signer: first.signer,
            sig: first.sig.clone(),
        })
    };
    let pool = AllocationBudget::new(MAX_EVIDENCE_FRAME_BYTES);
    for (pair, reversed) in [
        (
            NativeEvidence::ProposalEquivocation(Box::new(proposal(1)), Box::new(proposal(2))),
            NativeEvidence::ProposalEquivocation(Box::new(proposal(2)), Box::new(proposal(1))),
        ),
        (
            NativeEvidence::TimeoutEquivocation(timeout(None), timeout(Some(qc(&first)))),
            NativeEvidence::TimeoutEquivocation(timeout(Some(qc(&first))), timeout(None)),
        ),
        (
            NativeEvidence::ConflictingCertificates(qc(&first), qc(&second)),
            NativeEvidence::ConflictingCertificates(qc(&second), qc(&first)),
        ),
    ] {
        let expected = Evidence::from_native(&pair).unwrap();
        let canonical = expected.decode_native().unwrap();
        assert!(canonical == pair || canonical == reversed);
        assert_eq!(canonical.encode().unwrap(), expected.native_frame());
        for input in [&pair, &reversed] {
            let frame = Evidence::from_native_in(input, &pool).unwrap();
            assert_eq!(frame.as_slice(), expected.native_frame());
            assert_eq!(pool.reserved_bytes(), frame.as_slice().len());
            assert_eq!(
                Evidence::decode_native_frame_in(frame.as_slice(), &pool).unwrap(),
                canonical
            );
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn native_pair_logical_limit_precedes_pool_admission_and_keeps_its_original_cause() {
    let proof = Evidence::from_native(&native()).unwrap();
    let pair = proof.decode_native().unwrap();
    let NativeEvidence::VoteEquivocation(first, second) = &pair else {
        panic!("vote pair")
    };
    let left = norito::canonical_frame_len(first).unwrap();
    let total = left + norito::canonical_frame_len(second).unwrap();
    let pool = AllocationBudget::new(left);
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, total - 1, 64);
    let failure =
        norito::with_decode_limits_scope(limits, || Evidence::from_native_in(&pair, &pool))
            .unwrap_err();
    let EvidenceFrameError::Codec(CodecError::Resource(original)) = failure else {
        panic!("the right-frame logical refusal must precede pool admission")
    };
    assert_eq!(
        original.resource_error(),
        norito::core::DecodeResourceError::TotalAllocationExceeded {
            attempted: total as u64,
            limit: (total - 1) as u64,
        }
    );
    assert_eq!(pool.peak_reserved_bytes(), left);
    assert_eq!(pool.reserved_bytes(), 0);
    let empty = AllocationBudget::new(0);
    for malformed in [&[][..], &proof.native_frame()[1..]] {
        let ordinary = Evidence::decode_native_frame(malformed).unwrap_err();
        let Err(EvidenceFrameError::Codec(original)) =
            Evidence::decode_native_frame_in(malformed, &empty)
        else {
            panic!("malformed framing must fail before allocating a pair")
        };
        assert_eq!(ordinary.to_string(), original.to_string());
    }
    assert_eq!(empty.peak_reserved_bytes(), 0);
}

fn assert_original_depth_refusal(error: norito::Error, depth: usize, limit: usize) {
    use norito::core::{DecodeAttemptErrorKind, DecodeResourceError, classify_decode_attempt};
    assert_eq!(
        error.decode_resource_error(),
        Some(DecodeResourceError::NestingDepthExceeded {
            depth,
            limit,
            context: "decode budget",
        })
    );
    let norito::Error::ScopedDecodeResource(original) = &error else {
        panic!("nested evidence must preserve its original scoped refusal: {error:?}")
    };
    let original = original.clone();
    let transported = norito::json::Error::from_decode_resource(error).into_core_error();
    assert!(matches!(
        &transported,
        norito::Error::ScopedDecodeResource(actual) if actual == &original
    ));
    // Retired scope identity survives transport, but cannot acquire authority from
    // a later caller with the same numeric limit.
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, limit);
    let stale = norito::with_decode_limits_scope(limits, || {
        classify_decode_attempt(|| Err::<(), _>(transported))
    })
    .unwrap_err();
    assert_eq!(stale.kind(), DecodeAttemptErrorKind::Invalid);
    assert!(matches!(
        stale.error(),
        norito::Error::ScopedDecodeResource(actual) if actual == &original
    ));
}

#[test]
fn nested_native_evidence_resource_refusal_is_preserved_and_retryable() {
    #[derive(norito::Encode, norito::Decode, norito::derive::JsonDeserialize)]
    struct UncheckedEvidence {
        native: Vec<u8>,
    }
    let evidence = Evidence::from_native(&native()).unwrap();
    let binary = evidence.encode();
    let json = norito::json::to_json(&evidence).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 4);
    norito::with_decode_limits_scope(limits, || {
        let wire = UncheckedEvidence::decode_all(&mut binary.as_slice()).unwrap();
        assert_eq!(wire.native, evidence.native);
    });
    let error =
        norito::with_decode_limits_scope(limits, || Evidence::decode_all(&mut binary.as_slice()))
            .unwrap_err();
    assert_original_depth_refusal(error, 5, 4);
    // JSON has no outer binary field scope, so the same native depth is one lower.
    let json_limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 3);
    norito::with_decode_limits_scope(json_limits, || {
        let wire: UncheckedEvidence = norito::json::from_str(&json).unwrap();
        assert_eq!(wire.native, evidence.native);
    });
    let error =
        norito::with_decode_limits_scope(json_limits, || norito::json::from_str::<Evidence>(&json))
            .unwrap_err();
    assert!(
        matches!(&error, norito::json::Error::ScopedDecodeResource(_)),
        "{error:?}"
    );
    assert_original_depth_refusal(error.into_core_error(), 4, 3);
    assert_eq!(
        Evidence::decode_all(&mut binary.as_slice()).unwrap(),
        evidence
    );
    assert_eq!(norito::json::from_str::<Evidence>(&json).unwrap(), evidence);
    assert_eq!(evidence.encode(), binary);
}

#[test]
fn native_evidence_roundtrips_with_exact_attribution() {
    let record = record();
    assert_eq!(
        EvidenceRecord::decode_all(&mut record.encode().as_slice()).unwrap(),
        record
    );
    let json = norito::json::to_value(&record).unwrap();
    assert_eq!(
        norito::json::from_value::<EvidenceRecord>(json.clone()).unwrap(),
        record
    );
    for field in [
        "evidence",
        "attribution",
        "recorded_at_height",
        "recorded_at_view",
        "recorded_at_ms",
        "penalty_status",
    ] {
        let mut missing = json.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            norito::json::from_value::<EvidenceRecord>(missing).is_err(),
            "missing {field}"
        );
    }
    for field in [
        "scope",
        "instance",
        "height",
        "epoch",
        "context_id",
        "authority_generation",
        "offenders",
        "safety_violation",
    ] {
        let mut missing = json.clone();
        missing
            .as_object_mut()
            .unwrap()
            .get_mut("attribution")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(
            norito::json::from_value::<EvidenceRecord>(missing).is_err(),
            "missing attribution {field}"
        );
    }
}
#[test]
fn native_evidence_rejects_removed_authority_wrapper_and_malformed_frames() {
    let evidence = Evidence::from_native(&native()).unwrap();
    for value in [
        norito::json!({}),
        norito::json!({"equivocation": {}}),
        norito::json!({"native": [], "context": {}}),
    ] {
        assert!(norito::json::from_value::<Evidence>(value).is_err());
    }
    let mut suffixed = evidence.native.clone();
    suffixed.push(0);
    for frame in [
        Vec::new(),
        evidence.native[..evidence.native.len() - 1].to_vec(),
        suffixed,
        vec![0; MAX_EVIDENCE_FRAME_BYTES + 1],
    ] {
        let malformed = Evidence { native: frame };
        assert!(malformed.decode_native().is_err());
        assert!(Evidence::decode_all(&mut malformed.encode().as_slice()).is_err());
    }
}
#[test]
fn native_effects_require_parent_service_and_both_vectors_and_reject_retired_slots() {
    let empty = NposConsensusEffects::default();
    assert!(empty.is_empty());
    let effects = NposConsensusEffects {
        parent_service_commit_qc: None,
        evidence_admissions: NposEvidenceAdmissions::from_untrusted(vec![
            Evidence::from_native(&native()).expect("original native admission"),
        ]),
        penalty_actions: NposPenaltyActions::default(),
    };
    assert!(!effects.is_empty());
    assert_eq!(
        NposConsensusEffects::decode_all(&mut effects.encode().as_slice()).unwrap(),
        effects
    );
    let json = norito::json::to_value(&effects).unwrap();
    assert_eq!(
        norito::json::from_value::<NposConsensusEffects>(json.clone()).unwrap(),
        effects
    );
    for field in [
        "parent_service_commit_qc",
        "evidence_admissions",
        "penalty_actions",
    ] {
        let mut missing = json.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            norito::json::from_value::<NposConsensusEffects>(missing).is_err(),
            "missing {field}"
        );
    }
    for field in ["finalized_global_beacon_pulse", "v2_evidence_admissions"] {
        let mut retired = json.clone();
        retired
            .as_object_mut()
            .unwrap()
            .insert(field.into(), norito::json::Value::Null);
        assert!(
            norito::json::from_value::<NposConsensusEffects>(retired).is_err(),
            "retired {field}"
        );
    }
}

#[test]
fn lane_attribution_roundtrip_preserves_native_height_and_original_root_cut() {
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        block::consensus::{EvidenceScope, LaneEvidenceScope},
        sumeragi_lanes::SumeragiLaneStakeBinding,
    };
    use iroha_model_base::topology::LaneId;
    let mut record = record();
    let parent = u64::MAX - 2;
    let scope = LaneEvidenceScope {
        lane: LaneId::new(7),
        incarnation: [0x31; 32],
        created_at: 23,
        admission_parent_height: parent,
        admission_parent_hash: HashOf::from_untyped_unchecked(Hash::new(b"original parent")),
        admission_parent_core_hash: [0x32; 32],
        admission_parent_result: [0x33; 32],
    };
    record.attribution.scope = EvidenceScope::Lane(scope);
    record.attribution.height = 9;
    record.recorded_at_height = parent + 1;
    record.attribution.offenders[0].lane_stake = Some(SumeragiLaneStakeBinding {
        owner_lane: LaneId::new(0),
        validator: Hash::new(b"original account"),
        activation_height: 11,
        tenure: Hash::new(b"original escrow and registration"),
    });
    let wire = record.encode();
    assert_eq!(
        EvidenceRecord::decode_all(&mut wire.as_slice()).unwrap(),
        record
    );
    let json = norito::json::to_value(&record).unwrap();
    assert_eq!(
        norito::json::from_value::<EvidenceRecord>(json).unwrap(),
        record
    );
    assert_eq!(record.attribution.height, 9);
    assert_eq!(record.recorded_at_height, u64::MAX - 1);
    for field in [
        "lane",
        "incarnation",
        "created_at",
        "admission_parent_height",
        "admission_parent_hash",
        "admission_parent_core_hash",
        "admission_parent_result",
    ] {
        let mut missing = norito::json::to_value(&scope).unwrap();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            norito::json::from_value::<LaneEvidenceScope>(missing).is_err(),
            "missing {field}"
        );
    }
    let mut substituted = norito::json::to_value(&scope).unwrap();
    substituted
        .as_object_mut()
        .unwrap()
        .insert("global_offence_height".into(), 9_u64.into());
    assert!(norito::json::from_value::<LaneEvidenceScope>(substituted).is_err());
}

#[test]
fn native_parent_service_original_is_required_nonempty_bundle_input() {
    let effects = NposConsensusEffects {
        parent_service_commit_qc: Some(
            iroha_data_model::consensus::NposParentServiceCommitQc::from_untrusted(vec![
                0x19, 0x2a, 0x3b,
            ]),
        ),
        ..Default::default()
    };
    assert!(!effects.is_empty());
    assert_eq!(
        NposConsensusEffects::decode_all(&mut effects.encode().as_slice()).unwrap(),
        effects
    );
    let json = norito::json::to_value(&effects).unwrap();
    assert_eq!(
        norito::json::from_value::<NposConsensusEffects>(json).unwrap(),
        effects
    );
    assert_ne!(
        iroha_crypto::HashOf::new(&effects),
        iroha_crypto::HashOf::new(&NposConsensusEffects::default())
    );
}

#[test]
fn committed_record_rejects_the_unwrapped_native_evidence_layout() {
    #[derive(Encode)]
    struct UnwrappedRecord {
        evidence: Evidence,
        attribution: EvidenceAttribution,
        recorded_at_height: u64,
        recorded_at_view: u64,
        recorded_at_ms: u64,
        penalty_status: EvidencePenaltyStatus,
    }
    let current = record();
    let RecordedEvidenceV1::Native(original) = current.evidence.clone() else {
        panic!("native fixture")
    };
    assert_eq!(
        original.decode_native().unwrap(),
        Evidence::from_native(&native())
            .unwrap()
            .decode_native()
            .unwrap()
    );
    let retired = UnwrappedRecord {
        evidence: original,
        attribution: current.attribution,
        recorded_at_height: current.recorded_at_height,
        recorded_at_view: current.recorded_at_view,
        recorded_at_ms: current.recorded_at_ms,
        penalty_status: current.penalty_status,
    }
    .encode();
    assert!(EvidenceRecord::decode_all(&mut retired.as_slice()).is_err());
}

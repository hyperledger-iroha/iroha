//! Field-5 evidence transport, independent original-owner identity and refusal recovery.

use super::*;
use crate::block::consensus::Evidence;
use iroha_allocation::{AllocationCharge, AllocationRefusal, RetainedPayload};
use iroha_schema::{IntoSchema, MetaMap, TypeId};
use iroha_sumeragi::{
    message::{Evidence as NativeEvidence, Vote, VoteKind},
    types::{EpochId, Hash32, SIGNATURE_LEN, Signature as VoteSignature},
};
use norito::core::{DecodeFlagsGuard, DecodeFromSlice, Encoder, header_flags};
use std::alloc::Layout;

fn vote_pair(signer: u32) -> Evidence {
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
        signer,
        sig: VoteSignature([5; SIGNATURE_LEN]),
    };
    let mut second = first.clone();
    second.block_hash = Hash32([6; 32]);
    Evidence::from_native(&NativeEvidence::VoteEquivocation(first, second)).unwrap()
}

fn original_block() -> SignedBlock {
    let mut block = fixture(0);
    block.payload.npos_consensus_effects = Some(NposConsensusEffects {
        evidence_admissions: NposEvidenceAdmissions::from_untrusted(vec![
            vote_pair(1),
            vote_pair(2),
        ]),
        ..NposConsensusEffects::default()
    });
    block
}

fn frames(block: &SignedBlock) -> &NposEvidenceAdmissions {
    &block.npos_consensus_effects().unwrap().evidence_admissions
}

#[test]
fn borrowed_vote_pair_matches_the_native_frame_in_both_orders() {
    let pair = vote_pair(1);
    let native = pair.decode_native().unwrap();
    assert_eq!(
        pair.native_frame(),
        norito::encode_canonical(&native).unwrap()
    );
    let NativeEvidence::VoteEquivocation(left, right) = native else {
        panic!("vote pair")
    };
    let reversed = NativeEvidence::VoteEquivocation(right, left);
    assert_eq!(Evidence::from_native(&reversed).unwrap(), pair);
}

#[test]
fn evidence_admissions_preserve_original_wire_schema_json_and_order() {
    let encode = |value: &dyn SerializePayload| {
        let mut bytes = Vec::new();
        value
            .serialize(&mut Encoder::for_buffer(&mut bytes))
            .unwrap();
        bytes
    };
    for flags in [0, header_flags::COMPACT_LEN] {
        let _flags = DecodeFlagsGuard::enter(flags);
        for values in [Vec::new(), vec![vote_pair(2), vote_pair(1), vote_pair(2)]] {
            let original = NposEvidenceAdmissions::from_untrusted(values.clone());
            let bytes = encode(&values);
            assert_eq!(encode(&original), bytes);
            assert_eq!(original.encoded_len_hint(), values.encoded_len_hint());
            assert_eq!(original.encoded_len_exact(), values.encoded_len_exact());
            let (decoded, used) = NposEvidenceAdmissions::decode_from_slice(&bytes).unwrap();
            assert_eq!(used, bytes.len());
            assert_eq!(decoded, original);
            assert_eq!(
                decoded.partial_cmp(&original),
                Some(std::cmp::Ordering::Equal)
            );
            assert!(IntoIterator::into_iter(&decoded).eq(&values));
            let json = norito::json::to_json(&values).unwrap();
            assert_eq!(norito::json::to_json(&original).unwrap(), json);
            assert_eq!(
                norito::json::to_json_bounded(&original, json.len()).unwrap(),
                json
            );
            assert!(norito::json::to_json_bounded(&original, json.len() - 1).is_err());
            assert_eq!(
                norito::json::from_json::<NposEvidenceAdmissions>(&json).unwrap(),
                original
            );
            let value = norito::json::to_value(&original).unwrap();
            assert_eq!(
                norito::json::from_value::<NposEvidenceAdmissions>(value).unwrap(),
                original
            );
        }
    }
    assert_eq!(NposEvidenceAdmissions::id(), Vec::<Evidence>::id());
    assert_eq!(
        NposEvidenceAdmissions::type_name(),
        Vec::<Evidence>::type_name()
    );
    let mut schema = MetaMap::new();
    NposEvidenceAdmissions::update_schema_map(&mut schema);
    Vec::<Evidence>::update_schema_map(&mut schema);
    assert_eq!(
        schema.get::<NposEvidenceAdmissions>(),
        schema.get::<Vec<Evidence>>()
    );
    assert!(schema.get::<Evidence>().is_some());
}

#[test]
fn field5_evidence_keeps_exact_source_and_control_through_clone_retry_and_retirement() {
    let original = original_block();
    let pool = AllocationBudget::new(1 << 20);
    let (source, span) = source_for(&original, &pool);
    let floor = pool.reserved_bytes();
    let limits = norito::canonical_decode_limits(span.end - span.start);
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
    let mut other = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
    let admitted = decoder.decode(&source, span, limits).unwrap();
    let distinct = other.decode(&source, span, limits).unwrap();
    assert_eq!(admitted, original);
    assert_eq!(admitted, distinct);
    assert_eq!(
        admitted.encode_wire().unwrap(),
        original.encode_wire().unwrap()
    );
    assert!(frames(&admitted).admitted_to(&pool));
    assert!(!frames(&original).admitted_to(&pool));
    assert!(
        decoder
            .retains_npos_evidence_custody(&source, &admitted)
            .unwrap()
    );
    assert!(
        !decoder
            .retains_npos_evidence_custody(&source, &distinct)
            .unwrap()
    );
    assert!(
        !decoder
            .retains_npos_evidence_custody(&source, &original)
            .unwrap()
    );
    let (substitute, _) = source_for(&original, &pool);
    assert!(matches!(
        decoder.retains_npos_evidence_custody(&substitute, &admitted),
        Err(PreparedSignatureBlockError::SourceChanged)
    ));
    let foreign = AllocationBudget::new(1 << 20);
    let (foreign_source, _) = source_for(&original, &foreign);
    assert!(matches!(
        decoder.retains_npos_evidence_custody(&foreign_source, &admitted),
        Err(PreparedSignatureBlockError::Source)
    ));
    let retry = decoder.decode(&source, span, limits).unwrap();
    let cloned = admitted.clone();
    assert!(NposEvidenceAdmissions::ptr_eq(
        frames(&retry),
        frames(&cloned)
    ));
    assert_eq!(
        frames(&admitted)[1].native_frame().as_ptr(),
        frames(&cloned)[1].native_frame().as_ptr()
    );
    decoder.clear_consumed();
    assert!(
        !decoder
            .retains_npos_evidence_custody(&source, &cloned)
            .unwrap()
    );
    drop((other, decoder, admitted, retry, distinct, substitute));
    assert!(frames(&cloned).admitted_to(&pool));
    assert!(pool.reserved_bytes() > floor);
    drop(cloned);
    assert_eq!(pool.reserved_bytes(), floor);
}

#[test]
fn field5_evidence_refusal_keeps_original_prefix_and_release_observation() {
    let original = original_block();
    let pool = AllocationBudget::new(1 << 20);
    let (source, span) = source_for(&original, &pool);
    let limits = norito::canonical_decode_limits(span.end - span.start);
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
    let NativeEvidence::VoteEquivocation(left, right) =
        frames(&original)[0].decode_native().unwrap()
    else {
        panic!("vote pair")
    };
    let left_size = norito::canonical_frame_len(&left).unwrap();
    let first_size = frames(&original)[0].native_frame().len();
    assert!(first_size > norito::canonical_frame_len(&right).unwrap());
    let prefix = BlockSignatures::allocation_layout().size()
        + Layout::array::<SequenceSpan>(2).unwrap().size()
        + Layout::array::<Evidence>(2).unwrap().size()
        + Layout::array::<AllocationCharge>(3).unwrap().size()
        + first_size;
    // The first pair fits. Once that original frame is retained the pool is
    // one byte short of the next comparison, including on a fresh replay.
    let blocker = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes() - prefix - (left_size - 1))
        .unwrap();
    let refusal = |decoder: &mut PreparedSignedBlockSignaturesDecode| {
        let Err(PreparedSignatureBlockError::EvidenceAdmissions(
            NposEvidenceAdmissionsCustodyError::Buffer(ChargedBufferError::Admission(cause)),
        )) = decoder.decode(&source, span, limits)
        else {
            panic!("expected native evidence comparison refusal")
        };
        cause
    };
    let first = refusal(&mut decoder);
    assert!(
        matches!(&first, AllocationRefusal::Capacity {requested_bytes, ..}
        if *requested_bytes == left_size)
    );
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes() - (left_size - 1));
    assert_eq!(refusal(&mut decoder), first);
    assert!(decoder.belongs_to(&pool));
    drop(blocker);
    let admitted = decoder.decode(&source, span, limits).unwrap();
    assert!(
        decoder
            .retains_npos_evidence_custody(&source, &admitted)
            .unwrap()
    );
    assert_eq!(admitted, original);
    drop((admitted, decoder, source));
    assert_eq!(pool.reserved_bytes(), 0);
}

#[allow(unsafe_code)]
fn selection(pool: &AllocationBudget, nonempty: bool) -> RetainedPayload<Vec<Evidence>> {
    let mut ledger = ChargedBuffer::<AllocationCharge>::new(2, pool).unwrap();
    let mut values = ChargedBuffer::<Evidence>::new(1, pool).unwrap();
    if nonempty {
        let proof = vote_pair(1);
        let mut bytes = ChargedBuffer::new(proof.native_frame().len(), pool).unwrap();
        bytes.append(proof.native_frame()).unwrap();
        // SAFETY: the preallocated array and ledger outlive the exact frame.
        let (native, charge) = unsafe { bytes.into_allocation_parts() };
        ledger.push_reserved(charge);
        values.push_reserved(Evidence { native });
    }
    // SAFETY: the last ledger slot owns the array. Each frame has its own
    // charge above. Both original allocations move directly to the closed owner.
    let (values, charge) = unsafe { values.into_allocation_parts() };
    ledger.push_reserved(charge);
    unsafe { RetainedPayload::try_new(values, ledger, pool) }
        .unwrap_or_else(|_| panic!("same pool"))
}

#[test]
fn original_selection_refuses_foreign_and_occupied_pools_without_losing_frames() {
    let pool = AllocationBudget::new(1 << 20);
    let foreign = AllocationBudget::new(1 << 20);
    let empty = NposEvidenceAdmissions::try_from_retained(selection(&pool, false), &pool)
        .unwrap_or_else(|_| panic!("unused storage must retire without a shell"));
    assert!(empty.is_empty());
    assert_eq!(pool.reserved_bytes(), 0);
    let original = selection(&pool, true);
    let array = original.get().as_ptr();
    let frame = original.get()[0].native_frame().as_ptr();
    let (original, cause) =
        NposEvidenceAdmissions::try_from_retained(original, &foreign).unwrap_err();
    assert!(matches!(
        cause,
        NposEvidenceAdmissionsCustodyError::ForeignPool
    ));
    let blocker = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let (original, cause) = NposEvidenceAdmissions::try_from_retained(original, &pool).unwrap_err();
    assert!(matches!(
        cause,
        NposEvidenceAdmissionsCustodyError::ControlAdmission(AllocationRefusal::Capacity { .. })
    ));
    drop(blocker);
    let held = pool.reserved_bytes();
    let value = NposEvidenceAdmissions::try_from_retained(original, &pool)
        .unwrap_or_else(|_| panic!("retry must keep the original owner"));
    let cloned = value.clone();
    assert!(NposEvidenceAdmissions::ptr_eq(&value, &cloned));
    drop(value);
    assert_eq!(
        pool.reserved_bytes(),
        held + NposEvidenceAdmissions::allocation_layout().size()
    );
    assert_eq!(cloned.as_ptr(), array);
    assert_eq!(cloned[0].native_frame().as_ptr(), frame);
    drop(cloned);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn empty_evidence_accepts_only_absence_or_an_allocation_free_sequence() {
    let pool = AllocationBudget::new(1 << 20);
    let mut original = fixture(0);
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
    for present in [false, true] {
        original.payload.npos_consensus_effects = present.then(NposConsensusEffects::default);
        let (source, span) = source_for(&original, &pool);
        let admitted = decoder
            .decode(
                &source,
                span,
                norito::canonical_decode_limits(span.end - span.start),
            )
            .unwrap();
        assert!(
            decoder
                .retains_npos_evidence_custody(&source, &admitted)
                .unwrap()
        );
        let mut changed = admitted.clone();
        changed.payload.npos_consensus_effects = (!present).then(NposConsensusEffects::default);
        assert!(
            !decoder
                .retains_npos_evidence_custody(&source, &changed)
                .unwrap()
        );
        if present {
            changed.payload.npos_consensus_effects = Some(NposConsensusEffects {
                evidence_admissions: NposEvidenceAdmissions::from_untrusted(Vec::with_capacity(2)),
                ..NposConsensusEffects::default()
            });
            assert_eq!(
                admitted.encode_wire().unwrap(),
                changed.encode_wire().unwrap()
            );
            assert!(
                !decoder
                    .retains_npos_evidence_custody(&source, &changed)
                    .unwrap()
            );
        }
        decoder.clear_consumed();
    }
}

#[test]
fn prepared_evidence_rejects_malformed_native_frame_before_publishing_any_control() {
    let mut block = original_block();
    let mut malformed = frames(&block).as_slice().to_vec();
    malformed[1].native.push(0);
    block
        .payload
        .npos_consensus_effects
        .as_mut()
        .unwrap()
        .evidence_admissions = NposEvidenceAdmissions::from_untrusted(malformed);
    let wire = block.encode_wire().unwrap();
    assert!(crate::block::decode_framed_signed_block(&wire).is_err());
    let pool = AllocationBudget::new(1 << 20);
    let (source, span) = source_for(&block, &pool);
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
    assert!(
        decoder
            .decode(&source, span, norito::canonical_decode_limits(wire.len()))
            .is_err()
    );
    assert!(
        !decoder
            .retains_npos_evidence_custody(&source, &block)
            .unwrap()
    );
    drop((decoder, source));
    assert_eq!(pool.reserved_bytes(), 0);
}

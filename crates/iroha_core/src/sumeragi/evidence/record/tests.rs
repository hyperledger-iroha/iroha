//! Actual canonical record claims, exact original-pool backing and immutable graph retirement.
use super::*;
use crate::{
    state::WorldReadOnly as _,
    sumeragi::evidence::observe,
    test_allocations::{allocations_during, refuse_one_layout_during},
};
use iroha_data_model::block::consensus::EvidenceScope;
use mv::storage::StorageReadOnly as _;

pub(super) fn claim() -> EvidenceRecord {
    let mut chain = super::super::tests::chain();
    chain.commit(Vec::new());
    let native = super::super::tests::conflict(&chain, 2);
    let proof = Evidence::from_native(&native).unwrap();
    let key = super::super::evidence_key(&proof);
    assert!(observe(chain.state(), &native).unwrap());
    chain.commit(Vec::new());
    let record = chain
        .state()
        .view()
        .world()
        .consensus_evidence()
        .get(&key)
        .unwrap()
        .canonical_projection();
    assert!(!record.attribution.offenders.is_empty());
    record
}
fn native_claim(record: &EvidenceRecord) -> &Evidence {
    let RecordedEvidenceV1::Native(proof) = &record.evidence else {
        panic!("the genuine native fixture must retain its closed variant");
    };
    proof
}
fn parse(
    source: &str,
    pool: &AllocationBudget,
) -> Result<RetainedEvidenceRecord, EvidenceRecordRestoreError> {
    let mut parser = Parser::new(source);
    let record = parse_record(&mut parser, pool)?;
    parser.skip_ws();
    assert!(parser.eof());
    Ok(record)
}

/// Rejection category shared by the ordinary decoder and allocation-free restore.
#[derive(Debug, PartialEq, Eq)]
enum Rejection {
    Missing,
    Duplicate,
    Unknown,
    Variant,
    Proof,
}
fn ordinary_rejection(error: &json::Error) -> Rejection {
    match error {
        json::Error::MissingField { .. } => Rejection::Missing,
        // The derived closed-enum decoder reports an absent tag as text.
        json::Error::Message(message) if message == "missing `kind` field" => Rejection::Missing,
        json::Error::DuplicateField { .. } => Rejection::Duplicate,
        json::Error::UnknownField { .. } => Rejection::Unknown,
        json::Error::Message(message) if message == "unknown JSON enum variant" => {
            Rejection::Variant
        }
        json::Error::Message(_) => Rejection::Proof,
        other => panic!("unexpected ordinary decoder rejection: {other:?}"),
    }
}
fn restored_rejection(error: &json::Error) -> Rejection {
    let json::Error::WithPos {
        msg,
        byte: 0,
        line: 1,
        col: 1,
    } = error
    else {
        panic!("HC921 restore diagnostics must be fixed allocation-free errors\n{error:?}");
    };
    match *msg {
        "missing required evidence JSON field" => Rejection::Missing,
        "duplicate evidence JSON field" => Rejection::Duplicate,
        "unknown evidence JSON field" => Rejection::Unknown,
        "unknown JSON enum variant" | "unknown evidence JSON enum variant" => Rejection::Variant,
        "invalid native evidence proof" => Rejection::Proof,
        other => panic!("unexpected fixed restore diagnostic: {other}"),
    }
}
/// A failure inside a shared decoder keeps the ordinary decoder's exact text. A
/// restore-owned failure keeps its rejection category and source-order position;
/// the ordinary text names fields or codec causes in owned, uncharged strings.
fn assert_parity(restored: &json::Error, ordinary: &json::Error, shared: bool) {
    if shared {
        assert_eq!(restored.to_string(), ordinary.to_string());
    } else {
        assert_eq!(restored_rejection(restored), ordinary_rejection(ordinary));
    }
}

#[test]
fn retained_record_restore_and_borrowed_encoding_preserve_exact_canonical_schema() {
    let mut original = claim();
    for status in [
        EvidencePenaltyStatus::Pending,
        EvidencePenaltyStatus::Applied { height: 5 },
    ] {
        original.penalty_status = status;
        let source = json::to_json(&original).unwrap();
        let pool = AllocationBudget::new(1 << 20);
        let foreign = AllocationBudget::new(pool.limit_bytes());
        let record = parse(&source, &pool).unwrap();
        assert!(record.body_belongs_to(&pool));
        assert!(record.proof_belongs_to(&pool));
        assert!(!record.body_belongs_to(&foreign));
        assert!(!record.proof_belongs_to(&foreign));
        assert_eq!(record.canonical_projection(), original);
        assert_eq!(json::to_json(&record).unwrap(), source);
        assert_eq!(
            norito::encode_canonical(&record).unwrap(),
            norito::encode_canonical(&original).unwrap()
        );
        assert_eq!(
            record.allocation_bytes_in(&pool),
            Some(pool.reserved_bytes())
        );
        assert_eq!(record.allocation_bytes_in(&foreign), Some(0));
        assert!(pool.reserved_bytes() > native_claim(&original).native_frame().len());
        drop(record);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn retained_record_clone_status_and_last_owner_preserve_actual_backing_and_refund() {
    let original = claim();
    let source = json::to_json(&original).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let record = parse(&source, &pool).unwrap();
    let reserved = pool.reserved_bytes();
    let mut applied = None;
    let allocations = allocations_during(|| applied = Some(record.clone()));
    let mut applied = applied.unwrap();
    assert_eq!(allocations, 0);
    assert_eq!(record, applied);
    applied.penalty_status = EvidencePenaltyStatus::Applied { height: 5 };
    assert_ne!(record, applied);
    assert!(record.shares_body(&applied));
    assert_eq!(record.penalty_status, EvidencePenaltyStatus::Pending);
    assert_eq!(
        record.native_evidence().unwrap().native_frame().as_ptr(),
        applied.native_evidence().unwrap().native_frame().as_ptr()
    );
    assert_eq!(
        record.attribution.offenders.as_ptr(),
        applied.attribution.offenders.as_ptr()
    );
    assert_eq!(
        record.attribution.offenders[0]
            .peer_id
            .public_key()
            .borrowed_parts()
            .unwrap()
            .1
            .as_ptr(),
        applied.attribution.offenders[0]
            .peer_id
            .public_key()
            .borrowed_parts()
            .unwrap()
            .1
            .as_ptr()
    );
    assert_eq!(pool.reserved_bytes(), reserved);
    drop(record);
    assert_eq!(pool.reserved_bytes(), reserved);
    drop(applied);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn retained_record_restore_proof_and_final_shell_refusals_keep_typed_original_cause() {
    let original = claim();
    let source = json::to_json(&original).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    // The bounded material discriminator reserves its decoder control first.
    let control = norito::core::DecodeBudgetContext::allocation_layout();
    let blocker = pool.try_reserve_bytes(pool.limit_bytes()).unwrap();
    let failure = parse(&source, &pool).unwrap_err();
    assert!(
        matches!(failure, EvidenceRecordRestoreError::Preparation(EvidencePreparationError::Admission(iroha_allocation::AllocationRefusal::Capacity { requested_bytes, .. })) if requested_bytes == control.size())
    );
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
    drop(blocker);
    // With the discriminator and closed kind tag funded, the native proof frame is the
    // first refused original demand and keeps its exact typed capacity cause.
    let proof_layout =
        std::alloc::Layout::array::<u8>(native_claim(&original).native_frame().len()).unwrap();
    let headroom = control.size() + 256;
    assert!(proof_layout.size() > headroom);
    let blocker = pool
        .try_reserve_bytes(pool.limit_bytes() - headroom)
        .unwrap();
    let failure = parse(&source, &pool).unwrap_err();
    assert!(
        matches!(failure, EvidenceRecordRestoreError::Preparation(EvidencePreparationError::Admission(iroha_allocation::AllocationRefusal::Capacity { requested_bytes, .. })) if requested_bytes == proof_layout.size())
    );
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes() - headroom);
    drop(blocker);
    let shell_layout = ChargedShared::<EvidenceRecordBody>::allocation_layout();
    let (failure, refused) = refuse_one_layout_during(shell_layout, || parse(&source, &pool));
    assert!(
        refused,
        "actual final shared control allocation must be reached"
    );
    assert!(
        matches!(failure, Err(EvidenceRecordRestoreError::Preparation(EvidencePreparationError::Allocator {requested_bytes})) if requested_bytes == shell_layout.size())
    );
    assert_eq!(
        pool.reserved_bytes(),
        0,
        "partial proof/keys/vector/ledger retire before their credit"
    );
    let record = parse(&source, &pool).unwrap();
    assert!(record.body_belongs_to(&pool));
    drop(record);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn native_restore_checks_frame_limit_before_proof_allocation() {
    use iroha_sumeragi::message::MAX_EVIDENCE_FRAME_BYTES as LIMIT;

    let pool = AllocationBudget::new(LIMIT);
    let held = pool.try_reserve_bytes(1).unwrap();
    let expected = pool.try_reserve_bytes(LIMIT).unwrap_err();
    let mut source = format!(r#"{{"native":[0{}]}}"#, ",0".repeat(LIMIT - 1));
    assert!(matches!(
        parse_native_proof(&mut Parser::new(&source), &pool),
        Err(EvidenceRecordRestoreError::Preparation(
            EvidencePreparationError::Admission(actual)
        )) if actual == expected
    ));
    assert_eq!(pool.reserved_bytes(), 1);

    // Norito charges each map and sequence entry during lexical preflight.
    // Admit exactly that work, leaving no credit for the proof's own buffer.
    source.insert_str(source.len() - 2, ",0");
    let entries = 1 + (LIMIT + 1);
    let limits = norito::DecodeLimits::new(LIMIT + 1, source.len(), entries, entries, 32);
    let mut failure = None;
    let allocations = norito::core::with_decode_limits_scope(limits, || {
        allocations_during(|| {
            failure = parse_native_proof(&mut Parser::new(&source), &pool).err();
        })
    });
    assert_eq!(allocations, 0);
    let Some(EvidenceRecordRestoreError::Json(error @ json::Error::WithPos { .. })) = failure
    else {
        panic!("HC925 oversized evidence must fail before decoder and pool admission");
    };
    assert_eq!(restored_rejection(&error), Rejection::Proof);
    assert_eq!(pool.reserved_bytes(), 1);
    drop(held);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn native_restore_funds_both_comparison_frames_from_the_original_proof_pool() {
    let original = claim();
    let source = json::to_json(&original).unwrap();
    let proof = native_claim(&original);
    let iroha_sumeragi::message::Evidence::ConflictingCertificates(left, right) =
        proof.decode_native().unwrap()
    else {
        panic!("expected the original certificate pair");
    };
    let lengths = [left, right].map(|qc| {
        norito::core::to_bytes_bounded(&qc, iroha_sumeragi::message::MAX_EVIDENCE_FRAME_BYTES)
            .unwrap()
            .len()
    });
    let execution = AllocationBudget::new(1 << 20);
    let preparation = AllocationBudget::new(1 << 20);
    let frame = proof.native_frame().len();
    let peak = frame + lengths[0] + lengths[1];
    let held = preparation
        .try_reserve_bytes(preparation.limit_bytes() - peak + 1)
        .unwrap();
    let parse = || parse_record_in_pools(&mut Parser::new(&source), &execution, &preparation);
    assert!(matches!(
        parse(),
        Err(EvidenceRecordRestoreError::Preparation(EvidencePreparationError::Admission(
            iroha_allocation::AllocationRefusal::Capacity { requested_bytes, reserved_bytes, .. }
        ))) if requested_bytes == lengths[1] && reserved_bytes + requested_bytes == preparation.limit_bytes() + 1
    ));
    assert_eq!(
        preparation.reserved_bytes(),
        preparation.limit_bytes() - peak + 1
    );
    assert_eq!(execution.reserved_bytes(), 0);
    drop(held);
    let held = preparation
        .try_reserve_bytes(preparation.limit_bytes() - peak)
        .unwrap();
    let restored = parse().unwrap();
    assert_eq!(restored.native_evidence(), Some(proof));
    drop(held);
    assert_eq!(preparation.reserved_bytes(), frame);
    drop(restored);
    assert_eq!(preparation.reserved_bytes(), 0);
    assert_eq!(execution.reserved_bytes(), 0);
}

#[test]
fn retained_record_body_rejects_equivalent_foreign_graph_pool_before_shell_allocation() {
    let original = claim();
    let source = json::to_json(&original.attribution).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let foreign = AllocationBudget::new(pool.limit_bytes());
    let attribution = super::super::super::evidence_history::restore_attribution(
        &mut Parser::new(&source),
        &foreign,
    )
    .unwrap();
    let mut frame =
        ChargedBuffer::new(native_claim(&original).native_frame().len(), &pool).unwrap();
    frame
        .append(native_claim(&original).native_frame())
        .unwrap();
    let frame_pointer = frame.as_slice().as_ptr();
    let graph_pointer = attribution.offenders.as_ptr();
    let mut frame = Some(frame);
    let mut admitted = super::super::AdmittedEvidence::from_verified(
        super::super::evidence_key(native_claim(&original)),
        attribution,
    );
    let mut failure = None;
    let allocations = allocations_during(|| {
        failure = Some(admitted.bind_body(&mut frame, &pool, &pool));
    });
    assert_eq!(failure.unwrap(), Err(EvidencePreparationError::Invariant));
    assert_eq!(allocations, 0);
    assert_eq!(frame.as_ref().unwrap().as_slice().as_ptr(), frame_pointer);
    assert_eq!(admitted.attribution().offenders.as_ptr(), graph_pointer);
    admitted.bind_body(&mut frame, &pool, &foreign).unwrap();
    assert!(frame.is_none());
    let mut failure = None;
    let allocations = allocations_during(|| {
        failure = Some(admitted.bind_body(&mut frame, &pool, &pool));
    });
    assert_eq!(failure.unwrap(), Err(EvidencePreparationError::Invariant));
    assert_eq!(allocations, 0);
    assert_eq!(admitted.native_frame().unwrap().as_ptr(), frame_pointer);
    let record = admitted
        .record(
            native_claim(&original),
            original.recorded_at_height,
            original.recorded_at_view,
            original.recorded_at_ms,
        )
        .unwrap();
    assert!(record.proof_belongs_to(&pool));
    assert!(record.body_belongs_to(&foreign));
    assert_eq!(
        record.allocation_bytes_in(&pool),
        Some(pool.reserved_bytes())
    );
    assert_eq!(
        record.allocation_bytes_in(&foreign),
        Some(foreign.reserved_bytes())
    );
    drop(admitted);
    drop(record);
    assert_eq!(pool.reserved_bytes(), 0);
    assert_eq!(foreign.reserved_bytes(), 0);
}

#[test]
fn evidence_storage_restore_requires_original_pool_before_either_map() {
    let source = r#"{"revert":{},"blocks":{}}"#;
    let pool = AllocationBudget::new(1 << 20);
    let initial = EvidenceStorage::initial_allocation_demand()
        .unwrap()
        .bytes();
    let occupied = pool.try_reserve_bytes(pool.limit_bytes()).unwrap();
    let expected = pool.try_reserve_bytes(initial).unwrap_err();
    assert!(
        matches!(
            restore_storage(source, &pool),
            Err(EvidenceRecordRestoreError::Storage(
                AdmittedStorageError::Allocation(actual)
            )) if actual == expected
        ),
        "HC992 evidence maps must refuse before using a foreign storage pool"
    );
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
    drop(occupied);
    let storage = restore_storage(source, &pool).unwrap();
    assert!(storage.allocation_budget().same_pool(&pool));
    assert!(
        !storage
            .allocation_budget()
            .same_pool(&AllocationBudget::new(pool.limit_bytes()))
    );
    assert_eq!(pool.reserved_bytes(), initial);
    assert_eq!(json::to_json(&storage).unwrap(), source);
    drop(storage);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn evidence_storage_refuses_private_undo_insertion_and_retries_same_source() {
    let key = Hash::new(b"retained tombstone");
    let source = format!(
        r#"{{"revert":{{{}:null}},"blocks":{{}}}}"#,
        json::to_json(&key).unwrap()
    );
    let initial = EvidenceStorage::initial_allocation_demand()
        .unwrap()
        .bytes();
    let writers = EvidenceStorage::writer_start_allocation_demand()
        .unwrap()
        .bytes();
    let pool = AllocationBudget::new(1 << 20);
    // Both original writers can open. The first COW insertion has no credit.
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - initial - writers)
        .unwrap();
    assert!(matches!(
        restore_storage(&source, &pool),
        Err(EvidenceRecordRestoreError::Storage(
            AdmittedStorageError::Allocation(iroha_allocation::AllocationRefusal::Capacity {
                reserved_bytes, limit_bytes, ..
            })
        )) if reserved_bytes == limit_bytes
    ));
    assert_eq!(
        pool.reserved_bytes(),
        pool.limit_bytes() - initial - writers
    );
    drop(held);
    let storage = restore_storage(&source, &pool).unwrap();
    assert!(storage.view().get(&key).is_none());
    assert_eq!(storage.snapshot().revert_map().get(&key), Some(&None));
    drop(storage);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn retained_record_storage_restores_complete_current_undo_claims_without_budgetless_decode() {
    let pending = claim();
    let mut applied = pending.clone();
    applied.penalty_status = EvidencePenaltyStatus::Applied { height: 5 };
    let key = super::super::evidence_key(native_claim(&pending));
    let absent = iroha_crypto::Hash::new(b"original predecessor absence");
    // Use the ordinary DTO writer as the independent schema oracle.
    let mut ordinary = mv::storage::Storage::new();
    ordinary.insert(key, pending);
    let mut block = ordinary.block();
    block.insert(key, applied);
    block.remove(absent);
    block.commit();
    let source = json::to_json(&ordinary).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let retained = restore_storage(&source, &pool).unwrap();
    let snapshot = retained.snapshot();
    let current = snapshot.current().get(&key).unwrap();
    let undo = snapshot.revert_map().get(&key).unwrap().as_ref().unwrap();
    assert_eq!(
        current.penalty_status,
        EvidencePenaltyStatus::Applied { height: 5 }
    );
    assert_eq!(undo.penalty_status, EvidencePenaltyStatus::Pending);
    assert!(current.body_belongs_to(&pool) && undo.body_belongs_to(&pool));
    assert!(current.proof_belongs_to(&pool) && undo.proof_belongs_to(&pool));
    assert_eq!(snapshot.revert_map().get(&absent), Some(&None));
    assert_eq!(json::to_json(&retained).unwrap(), source);
    let current_bytes = current.allocation_bytes_in(&pool).unwrap();
    let undo_bytes = undo.allocation_bytes_in(&pool).unwrap();
    assert_eq!(
        pool.reserved_bytes(),
        EvidenceStorage::initial_allocation_demand()
            .unwrap()
            .bytes()
            + current_bytes
            + undo_bytes
    );
    let original = undo.clone();
    assert!(original.shares_body(undo));
    drop(snapshot);
    retained
        .try_with_admitted_replacement(|_| Ok::<_, AdmittedStorageError>(()))
        .unwrap();
    assert!(retained.view().get(&key).unwrap().shares_body(&original));
    assert_eq!(
        retained.view().get(&key).unwrap().penalty_status,
        EvidencePenaltyStatus::Pending
    );
    assert!(retained.view().get(&absent).is_none());
    assert_eq!(retained.snapshot().revert_map().iter().count(), 0);
    drop(retained);
    assert_eq!(pool.reserved_bytes(), undo_bytes);
    drop(original);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn evidence_storage_publication_preserves_body_and_first_preimage_across_pools() {
    let execution = AllocationBudget::new(1 << 20);
    let proof = AllocationBudget::new(1 << 20);
    let record = claim();
    let key = super::super::evidence_key(native_claim(&record));
    let pending =
        RetainedEvidenceRecord::from_fixture_in_pools(record, &execution, &proof).unwrap();
    let body_bytes = execution.reserved_bytes();
    let frame_bytes = proof.reserved_bytes();
    let storage = EvidenceStorage::try_new_admitted(execution.clone()).unwrap();
    storage
        .try_with_admitted_block(|block| {
            block
                .try_insert_admitted(key, pending.clone())
                .map_err(|(_, e)| e)
        })
        .unwrap();
    let reader = storage.view();
    let mut applied = pending.clone();
    applied.penalty_status = EvidencePenaltyStatus::Applied { height: 5 };
    storage
        .try_with_admitted_block(|block| {
            let previous = block
                .try_insert_admitted(key, applied)
                .map_err(|(_, e)| e)?;
            assert!(previous.unwrap().shares_body(&pending));
            Ok::<_, AdmittedStorageError>(())
        })
        .unwrap();
    let snapshot = storage.snapshot();
    let current = snapshot.current().get(&key).unwrap();
    let preimage = snapshot.revert_map().get(&key).unwrap().as_ref().unwrap();
    assert_eq!(reader.get(&key).unwrap(), &pending);
    assert_eq!(preimage, &pending);
    assert_eq!(
        current.penalty_status,
        EvidencePenaltyStatus::Applied { height: 5 }
    );
    assert!(current.shares_body(&pending) && preimage.shares_body(&pending));
    assert!(current.body_belongs_to(&execution) && current.proof_belongs_to(&proof));
    assert_eq!(proof.reserved_bytes(), frame_bytes);
    drop(snapshot);
    drop(reader);
    drop(storage);
    assert_eq!(execution.reserved_bytes(), body_bytes);
    assert_eq!(proof.reserved_bytes(), frame_bytes);
    drop(pending);
    assert_eq!(execution.reserved_bytes(), 0);
    assert_eq!(proof.reserved_bytes(), 0);
}

#[test]
fn evidence_storage_copy_retains_both_original_sccp_claim_owners() {
    // Closed SCCP shape exercises the other body owner, without asserting a signature.
    let claim = json::to_json(&sccp_storage_claim_for_testing()).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let key = Hash::prehashed(parse(&claim, &pool).unwrap().sccp_evidence_id().unwrap());
    let literal = json::to_json(&key).unwrap();
    let source =
        format!(r#"{{"revert":{{{literal}:{{"value":{claim}}}}},"blocks":{{{literal}:{claim}}}}}"#);
    let storage = restore_storage(&source, &pool).unwrap();
    let original = storage.snapshot();
    let bytes = pool.reserved_bytes();
    let copy = EvidenceStorage::try_from_snapshot_admitted(&original, pool.clone()).unwrap();
    let copied = copy.snapshot();
    let current = original.current().get(&key).unwrap();
    let undo = original.revert_map().get(&key).unwrap().as_ref().unwrap();
    assert!(current.body_belongs_to(&pool) && undo.body_belongs_to(&pool));
    assert!(current.shares_body(copied.current().get(&key).unwrap()));
    assert!(undo.shares_body(copied.revert_map().get(&key).unwrap().as_ref().unwrap()));
    assert_eq!(
        pool.reserved_bytes(),
        bytes
            + EvidenceStorage::initial_allocation_demand()
                .unwrap()
                .bytes()
    );
    drop(copied);
    drop(original);
    drop(storage);
    assert_eq!(pool.reserved_bytes(), bytes);
    assert_eq!(json::to_json(&copy).unwrap(), source);
    drop(copy);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn evidence_storage_rejects_partial_unsorted_duplicate_and_unwrapped_rows() {
    let record = json::to_json(&claim()).unwrap();
    let mut keys = [Hash::new(b"first"), Hash::new(b"second")];
    keys.sort_unstable();
    let [a, b] = keys.map(|key| json::to_json(&key).unwrap());
    let pool = AllocationBudget::new(1 << 20);
    for source in [
        format!(r#"{{"revert":{{{a}:null}},"blocks":{{{a}:{record},{a}:{record}}}}}"#),
        format!(r#"{{"revert":{{}},"blocks":{{{b}:{record},{a}:{record}}}}}"#),
        format!(r#"{{"blocks":{{{a}:{record}}},"revert":{{{a}:null,{a}:null}}}}"#),
        format!(r#"{{"blocks":{{{a}:{record}}},"revert":{{{b}:null,{a}:null}}}}"#),
        format!(r#"{{"blocks":{{}},"revert":{{{a}:{record}}}}}"#),
        format!(r#"{{"blocks":{{}},"revert":{{{a}:{{}}}}}}"#),
        format!(r#"{{"blocks":{{}},"revert":{{{a}:{{"value":{record},"value":{record}}}}}}}"#),
        format!(r#"{{"revert":{{}},"blocks":{{{a}:{record}}},"blocks":{{}}}}"#),
        format!(r#"{{"blocks":{{{a}:{record}}},"revert":{{}},"revert":{{}}}}"#),
        format!(r#"{{"revert":{{}},"blocks":{{{a}:{record}}},"extra":null}}"#),
        format!(r#"{{"blocks":{{{a}:{record}}}}}"#),
        format!(r#"{{"revert":{{}},"blocks":{{{a}:{record}}}}} null"#),
    ] {
        assert!(matches!(
            restore_storage(&source, &pool),
            Err(EvidenceRecordRestoreError::Json(_))
        ));
        assert_eq!(pool.reserved_bytes(), 0);
    }
    let source = format!(
        r#"{{"bloc\u006bs":{{{a}:{record}}},"revert":{{{a}:{{"val\u0075e":{record}}},{b}:null}}}}"#
    );
    let storage = restore_storage(&source, &pool).unwrap();
    let snapshot = storage.snapshot();
    assert_eq!(
        snapshot.current().get(&keys[0]),
        snapshot.revert_map().get(&keys[0]).unwrap().as_ref()
    );
    assert_eq!(snapshot.revert_map().get(&keys[1]), Some(&None));
    drop(snapshot);
    drop(storage);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn retained_record_restore_keeps_resource_refusal_and_canonical_negative_priority() {
    let original = claim();
    let source = json::to_json(&original).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let limits = norito::core::DecodeLimits::new(1 << 20, 1 << 20, 1 << 20, 0, 128);
    let error =
        norito::core::with_decode_limits_scope(limits, || parse(&source, &pool)).unwrap_err();
    assert!(
        matches!(error, EvidenceRecordRestoreError::Logical(ref error) if error.is_decode_resource_limit())
    );
    assert_eq!(pool.reserved_bytes(), 0);
    for (source, shared) in [
        ("{}", false),
        (
            "{\"evidence\":{\"kind\":\"native\",\"value\":{\"native\":[]}}}",
            false,
        ),
        ("{\"attribution\":{}}", true),
    ] {
        let ordinary = json::from_str::<EvidenceRecord>(source).unwrap_err();
        let restored = parse(source, &pool).unwrap_err();
        let EvidenceRecordRestoreError::Json(actual) = restored else {
            panic!("canonical failure remains syntax")
        };
        assert_parity(&actual, &ordinary, shared);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn retained_record_reordered_fields_preserve_canonical_values_and_first_invalid_field() {
    let original = claim();
    let evidence = json::to_json(&original.evidence).unwrap();
    let attribution = json::to_json(&original.attribution).unwrap();
    let status = json::to_json(&original.penalty_status).unwrap();
    let source = format!(
        "{{\"penalty_status\":{status},\"recorded_at_ms\":{},\"attribution\":{attribution},\"recorded_at_view\":{},\"evidence\":{evidence},\"recorded_at_height\":{}}}",
        original.recorded_at_ms, original.recorded_at_view, original.recorded_at_height,
    );
    let pool = AllocationBudget::new(1 << 20);
    let ordinary = json::from_str::<EvidenceRecord>(&source).unwrap();
    let restored = parse(&source, &pool).unwrap();
    assert_eq!(restored.canonical_projection(), ordinary);
    assert_eq!(
        json::to_json(&restored).unwrap(),
        json::to_json(&ordinary).unwrap()
    );
    drop(restored);
    assert_eq!(pool.reserved_bytes(), 0);
    // Both fields are invalid. Source order, rather than a fabricated fixed schema
    // order, selects the canonical first error and retains its failed prefix.
    for (source, proof_first) in [
        (
            "{\"attribution\":{},\"evidence\":{\"kind\":\"native\",\"value\":{\"native\":[]}}}",
            false,
        ),
        (
            "{\"evidence\":{\"kind\":\"native\",\"value\":{\"native\":[]}},\"attribution\":{}}",
            true,
        ),
    ] {
        let ordinary = json::from_str::<EvidenceRecord>(source).unwrap_err();
        let restored = parse(source, &pool).unwrap_err();
        let EvidenceRecordRestoreError::Json(actual) = restored else {
            panic!("canonical first field failure remains syntax");
        };
        assert_parity(&actual, &ordinary, !proof_first);
        if proof_first {
            assert_eq!(restored_rejection(&actual), Rejection::Proof);
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn retained_record_nested_invalid_keys_match_peer_decoder_category_and_source_order() {
    let original = claim();
    let attribution = json::to_json(&original.attribution).unwrap();
    let original_key =
        json::to_json(original.attribution.offenders[0].peer_id.public_key()).unwrap();
    let pair = iroha_crypto::KeyPair::from_seed(vec![0x91; 32], iroha_crypto::Algorithm::Secp256k1);
    let canonical = pair.public_key().to_string();
    let payload_length = pair.public_key().borrowed_parts().unwrap().1.len() * 2;
    let invalid_point = format!(
        "{}{}",
        &canonical[..canonical.len() - payload_length],
        "0".repeat(payload_length)
    );
    assert!(invalid_point.parse::<iroha_crypto::PublicKey>().is_err());
    let pool = AllocationBudget::new(1 << 20);
    for invalid in ["not-a-canonical-key", invalid_point.as_str()] {
        let invalid = json::to_json(invalid).unwrap();
        let changed = attribution.replacen(&original_key, &invalid, 1);
        assert_ne!(changed, attribution);
        for (index, source) in [
            format!(
                "{{\"attribution\":{changed},\"evidence\":{{\"kind\":\"native\",\"value\":{{\"native\":[]}}}}}}"
            ),
            format!(
                "{{\"evidence\":{{\"kind\":\"native\",\"value\":{{\"native\":[]}}}},\"attribution\":{changed}}}"
            ),
        ].into_iter().enumerate() {
            let ordinary = json::from_str::<EvidenceRecord>(&source).unwrap_err();
            let restored = parse(&source, &pool).unwrap_err();
            let EvidenceRecordRestoreError::Json(actual) = restored else {
                panic!("canonical invalid peer/proof remains syntax");
            };
            // The attribution-first key failure is the shared peer decoder's own error.
            assert_parity(&actual, &ordinary, index == 0);
            if index == 0 {
                assert_eq!(
                    std::mem::discriminant(&actual),
                    std::mem::discriminant(&ordinary)
                );
            } else {
                assert_eq!(restored_rejection(&actual), Rejection::Proof);
            }
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }
}

#[test]
fn native_owner_rejects_sccp_material_and_generation_scope_without_charging_or_fallback() {
    use iroha_data_model::{
        isi::sccp::SubmitSccpForgeryEvidenceV1,
        sccp::native::{SccpForgeryRecordV1, SccpForgeryRuleV1},
    };
    let original = claim();
    let pool = AllocationBudget::new(1 << 20);
    // DATA only: these zeros are not a valid BLS certificate or a verified forgery.
    let mut unsupported = original.clone();
    unsupported.evidence = RecordedEvidenceV1::SccpForgery(Box::new(SccpForgeryRecordV1 {
        evidence: SubmitSccpForgeryEvidenceV1 {
            qc: [0; 116],
            header: [0; 221],
            aggregate_signature: [0; 96],
            anchor: None,
        },
        rule: SccpForgeryRuleV1::E1,
        generation: 1,
        start_height: 1,
        offenders: Vec::new(),
    }));
    let text = json::to_json(&unsupported).unwrap();
    assert!(matches!(
        parse(&text, &pool),
        Err(EvidenceRecordRestoreError::Json(_))
    ));
    assert!(matches!(
        RetainedEvidenceRecord::from_fixture(unsupported, &pool),
        Err(EvidenceRecordRestoreError::UnsupportedSccp)
    ));
    assert_eq!(pool.reserved_bytes(), 0);
    let mut mixed = original.clone();
    mixed.attribution.scope = EvidenceScope::SccpGeneration { generation: 1 };
    let text = json::to_json(&mixed).unwrap();
    assert!(matches!(
        parse(&text, &pool),
        Err(EvidenceRecordRestoreError::UnsupportedSccp)
    ));
    assert!(matches!(
        RetainedEvidenceRecord::from_fixture(mixed, &pool),
        Err(EvidenceRecordRestoreError::UnsupportedSccp)
    ));
    assert_eq!(
        pool.reserved_bytes(),
        0,
        "native proof prefix is retired on later scope refusal"
    );
}

#[test]
fn closed_native_envelope_reorders_without_accepting_bare_or_unknown_material() {
    let original = claim();
    let proof = json::to_json(native_claim(&original)).unwrap();
    let expected = json::to_json(&original.evidence).unwrap();
    let canonical = json::to_json(&original).unwrap();
    let pool = AllocationBudget::new(1 << 20);
    let reordered = format!("{{\"value\":{proof},\"kind\":\"native\"}}");
    let source = canonical.replacen(&expected, &reordered, 1);
    let restored = parse(&source, &pool).unwrap();
    assert_eq!(restored.canonical_projection(), original);
    assert_eq!(json::to_json(&restored).unwrap(), canonical);
    drop(restored);
    for (envelope, rejection) in [
        (proof.clone(), Rejection::Unknown),
        (
            format!("{{\"kind\":\"unrecognized\",\"value\":{proof}}}"),
            Rejection::Variant,
        ),
        (
            format!("{{\"kind\":\"native\",\"kind\":\"native\",\"value\":{proof}}}"),
            Rejection::Duplicate,
        ),
        (
            format!("{{\"kind\":\"native\",\"value\":{proof},\"value\":{proof}}}"),
            Rejection::Duplicate,
        ),
        (
            format!("{{\"kind\":\"native\",\"value\":{proof},\"extra\":0}}"),
            Rejection::Unknown,
        ),
        (format!("{{\"value\":{proof}}}"), Rejection::Missing),
        ("{\"kind\":\"native\"}".into(), Rejection::Missing),
    ] {
        let source = canonical.replacen(&expected, &envelope, 1);
        let ordinary = json::from_str::<EvidenceRecord>(&source).unwrap_err();
        let EvidenceRecordRestoreError::Json(error) = parse(&source, &pool).unwrap_err() else {
            panic!("closed envelope errors retain canonical syntax classification");
        };
        // Envelope checks are restore-owned: fixed text, ordinary category.
        assert_parity(&error, &ordinary, false);
        assert_eq!(restored_rejection(&error), rejection);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

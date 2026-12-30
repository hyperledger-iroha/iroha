//! Original-pool admission, rollback and publication of the World evidence table.

use super::{
    AllocationBudget, EvidenceStorage, LaneConfig, RetainedEvidenceRecord, StorageReadOnly as _,
    World, WorldConstructionError, WorldReadOnly as _,
};
use crate::sumeragi::evidence::record::{parse_record, sccp_storage_claim_for_testing};
use iroha_crypto::Hash;
use iroha_data_model::block::consensus::EvidencePenaltyStatus;
use mv::storage::AdmittedStorageError;

// This exercises storage custody only. The unverified claim has no authority to slash.
fn claim(source: &AllocationBudget) -> (Hash, RetainedEvidenceRecord) {
    let text = norito::json::to_json(&sccp_storage_claim_for_testing()).unwrap();
    let record = parse_record(&mut norito::json::Parser::new(&text), source).unwrap();
    let key = Hash::prehashed(record.sccp_evidence_id().unwrap());
    (key, record)
}

#[test]
fn evidence_table_requires_exact_original_initial_demand() {
    let initialize =
        |source: &AllocationBudget| -> Result<EvidenceStorage, WorldConstructionError> {
            Ok(initial_world_field!(consensus_evidence, source))
        };
    let demand = EvidenceStorage::initial_allocation_demand()
        .unwrap()
        .bytes();
    let source = AllocationBudget::new(demand - 1);
    assert!(matches!(
        initialize(&source),
        Err(WorldConstructionError::Storage(
            AdmittedStorageError::Allocation(_)
        ))
    ));
    assert_eq!(source.reserved_bytes(), 0);
    source.set_limit_bytes(demand);
    let table = initialize(&source).unwrap();
    assert!(table.allocation_budget().same_pool(&source));
    assert_eq!(source.reserved_bytes(), demand);
    drop(table);
    assert_eq!(source.reserved_bytes(), 0);
}

#[test]
fn evidence_transaction_refusal_returns_original_claim_and_retry_can_roll_back() {
    let source = AllocationBudget::new(16 << 20);
    let world = World::try_with_execution_budget([], [], [], &source).unwrap();
    assert!(
        world
            .consensus_evidence
            .allocation_budget()
            .same_pool(&source)
    );
    let (key, record) = claim(&source);
    let mut block = world.try_block(&source).unwrap();
    assert!(
        block
            .consensus_evidence
            .allocation_budget()
            .same_pool(&source)
    );
    let before_tx = source.reserved_bytes();
    let mut tx = block.transaction_without_telemetry(LaneConfig::default(), 0);
    assert!(tx.consensus_evidence.allocation_budget().same_pool(&source));
    let held = source.reserved_bytes();
    source.set_limit_bytes(held);
    let ((returned_key, returned), error) = tx
        .consensus_evidence
        .try_insert_admitted(key, record.clone())
        .unwrap_err();
    assert!(matches!(error, AdmittedStorageError::Allocation(_)));
    assert_eq!(returned_key, key);
    assert!(returned.shares_body(&record));
    assert!(tx.consensus_evidence.is_empty());
    assert_eq!(source.reserved_bytes(), held);
    source.set_limit_bytes(16 << 20);
    assert!(
        tx.consensus_evidence
            .try_insert_admitted(returned_key, returned)
            .unwrap()
            .is_none()
    );
    assert!(source.reserved_bytes() > held);
    drop(tx);
    assert!(block.consensus_evidence.is_empty());
    assert_eq!(source.reserved_bytes(), before_tx);
}

#[test]
fn evidence_frozen_publication_retains_original_current_and_undo_bodies() {
    let source = AllocationBudget::new(16 << 20);
    let world = World::try_with_execution_budget([], [], [], &source).unwrap();
    let (key, record) = claim(&source);
    let mut block = world.try_block(&source).unwrap();
    let mut tx = block.transaction_without_telemetry(LaneConfig::default(), 0);
    assert!(
        tx.consensus_evidence
            .try_insert_admitted(key, record.clone())
            .unwrap()
            .is_none()
    );
    tx.apply();
    block.commit();
    // Change only the lifecycle scalar. The permanent SCCP body must remain shared.
    let mut block = world.try_block(&source).unwrap();
    let mut applied = record.clone();
    let status = EvidencePenaltyStatus::Applied { height: 10 };
    applied.penalty_status = status;
    let prior = block
        .consensus_evidence
        .try_insert_admitted(key, applied)
        .unwrap()
        .unwrap();
    assert!(prior.shares_body(&record));
    assert_eq!(prior.penalty_status, EvidencePenaltyStatus::Pending);
    block.begin_freeze();
    block.finish_freeze();
    assert_eq!(
        world
            .consensus_evidence
            .view()
            .get(&key)
            .unwrap()
            .penalty_status,
        EvidencePenaltyStatus::Pending
    );
    block.install_frozen_publication(&world).unwrap();
    block.try_prepare_frozen_publication().unwrap();
    block.publish_prepared();
    drop(block);
    {
        let view = world.view();
        let current = view.consensus_evidence().get(&key).unwrap();
        assert!(current.shares_body(&record));
        assert!(current.body_belongs_to(&source));
        assert_eq!(current.penalty_status, status);
    }
    let replacement = world.try_block_and_revert(&source).unwrap();
    let prior = replacement.consensus_evidence.get(&key).unwrap();
    assert!(prior.body_belongs_to(&source));
    assert!(prior.shares_body(&record));
    assert_eq!(prior.penalty_status, EvidencePenaltyStatus::Pending);
    drop(replacement);
    assert_eq!(
        world
            .consensus_evidence
            .view()
            .get(&key)
            .unwrap()
            .penalty_status,
        status
    );
}

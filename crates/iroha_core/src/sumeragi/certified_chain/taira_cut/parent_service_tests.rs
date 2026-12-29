//! Which certificate of A a preparation hands to a proposal of A+1.
//!
//! No test can sign a second certificate of A: the public originals hold one, and no test has the
//! keys of the real committee. So these tests compare the owner of the bytes, not the bytes. That
//! another certificate changes the block is tested in `sumeragi/node/taira_cut/trial/tests.rs`.

use super::*;
use crate::state::native_execution_tip::taira_cut_fixture::CutStore;

const A: u64 = 3;

fn source_refused<T>(result: Result<T, ParentServiceError>, expected: &str) {
    match result {
        Ok(_) => panic!("must be refused: {expected}"),
        Err(error) => assert!(error.to_string().contains(expected), "{error}: {expected}"),
    }
}

/// Address of the certificate bytes that the prepared carrier shares.
fn served(prepared: &ParentServicePreparation) -> *const u8 {
    let carrier = prepared.cut.as_ref().unwrap().carrier.as_ref().unwrap();
    let certificate = carrier.commit_certificate().unwrap();
    certificate.commit_qc().as_ptr()
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_preparation_serves_the_certificate_of_the_named_proof_file() {
    let store = CutStore::new();
    let view = store.state().view();
    let budget = view.execution_budget();
    let own = Arc::clone(store.kura().taira_cut_decisions().unwrap()[1]);
    let named = store
        .kura()
        .taira_cut_tip_from(store.archive.proof(A))
        .unwrap();
    let address = |decision: &TairaSourceAnchorV1| -> *const u8 {
        decision.archive_certificate().commit_qc().as_ptr()
    };
    assert_ne!(address(&own), address(&named));

    // As the executor prepares it: always the certificate of the seat's own archive.
    let mut ordinary = ParentServicePreparation::default();
    ordinary.prepare(&view, A).unwrap();
    let parent = ParentServicePreparation::archived_parent_carrier(&view)
        .unwrap()
        .unwrap();
    ordinary
        .prepare_producer_copy(&view, &parent, None)
        .unwrap();
    assert_eq!(served(&ordinary), address(&own));

    // As a trial prepares it.
    let mut trial = ParentServicePreparation::default();
    trial.prepare(&view, A).unwrap();
    trial.certify_parent_at_cut(&view, &named).unwrap();
    let parent = ParentServicePreparation::certified_parent_carrier(&named, &budget).unwrap();
    trial.prepare_producer_copy(&view, &parent, None).unwrap();
    assert_eq!(served(&trial), address(&named));
    assert_eq!(
        trial.proposal_original(&view, &parent).unwrap()[..],
        named.archive_certificate().commit_qc()[..]
    );
    // The parent itself stays the audited decision.
    assert!(Arc::ptr_eq(&trial.cut.as_ref().unwrap().parent, &own));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_named_certificate_is_refused_out_of_order_or_for_another_block() {
    let store = CutStore::new();
    let view = store.state().view();
    let [before, own] = store.kura().taira_cut_decisions().unwrap();
    let mut prepared = ParentServicePreparation::default();
    assert!(prepared.certify_parent_at_cut(&view, own).is_err());
    prepared.prepare(&view, A).unwrap();
    // The decision of A-1 is no parent of A+1.
    assert!(prepared.certify_parent_at_cut(&view, before).is_err());
    prepared.certify_parent_at_cut(&view, own).unwrap();
    let already = "the certificate of the archived parent was already prepared";
    source_refused(prepared.certify_parent_at_cut(&view, own), already);

    let mut copied = ParentServicePreparation::default();
    copied.prepare(&view, A).unwrap();
    let parent = ParentServicePreparation::archived_parent_carrier(&view)
        .unwrap()
        .unwrap();
    copied.prepare_producer_copy(&view, &parent, None).unwrap();
    source_refused(copied.certify_parent_at_cut(&view, own), already);
}

//! DA index hydration on a store adopted from the original Taira network.

use super::*;
use crate::{
    kura::taira_fixture::{Startup, replace_archived_hash},
    state::native_execution_tip::taira_fixture::{AdoptedTairaStore, Adoption},
};

/// Two committed current blocks after three archived heights.
fn adopted(startup: Startup) -> AdoptedTairaStore {
    AdoptedTairaStore::with(Adoption {
        stored: 3,
        committed: 2,
        startup,
        anchored: true,
    })
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn hydration_starts_after_an_audited_archive() {
    let store = adopted(Startup::Complete);
    let state = store.state();
    state.ensure_da_indexes_hydrated().unwrap();
    assert!(state.da_indexes_ready_for_proposal());
    // The empty indexes are what three bodies without a bundle produce.
    assert!(state.da_commitments.read().is_empty());
    assert!(state.da_confidential_compute.read().is_empty());
    assert!(state.da_shard_cursors.read().is_empty());
    assert!(state.da_pin_intents.read().is_empty());
    // A cut inside the archive reads no body at all.
    state.rewind_da_indexes_to_height(2).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_archive_without_an_audit_is_not_skipped() {
    // This is the failure that every adopted store had before the archived heights were skipped:
    // the loop starts at height 1, Kura refuses the predecessor body, and the verdict is kept.
    let store = adopted(Startup::Unaudited);
    let state = store.state();
    for _ in 0..2 {
        let error = state.ensure_da_indexes_hydrated().unwrap_err();
        let DaIndexHydrationError::Completed(DaIndexHydrationFailure::Storage { height, .. }) =
            error
        else {
            panic!("unexpected hydration refusal: {error:?}");
        };
        assert_eq!(height.get(), 1);
        assert!(state.da_indexes_hydrated.read().as_ref().unwrap().is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_hash_that_differs_from_the_archived_journal_is_refused() {
    for archived in 1..=3_u64 {
        let store = adopted(Startup::Complete);
        let other = store.hash(archived % 3 + 1);
        replace_archived_hash(store.kura(), archived, other);
        let error = store.state().ensure_da_indexes_hydrated().unwrap_err();
        let DaIndexHydrationError::Completed(DaIndexHydrationFailure::BlockHashMismatch {
            height,
            expected,
            actual,
        }) = error
        else {
            panic!("unexpected hydration refusal: {error:?}");
        };
        assert_eq!(height.get(), archived);
        assert_eq!((expected, actual), (store.hash(archived), other));
    }
}

/// Read every archived header of a captured original archive. The strict startup audit refuses
/// the whole store at the first header with a commitment, so this must hold for the real chain.
///
/// - `TAIRA_REAL_ARCHIVE`: original finality proofs, one `<height>.norito` for each height;
/// - `TAIRA_REAL_HEIGHT`: the last height to read.
///
/// It checks the links between the headers, not the certificates.
#[test]
#[ignore = "needs a captured archive"]
fn no_header_of_the_original_archive_commits_to_a_da_bundle() {
    use iroha_data_model::sumeragi_finality::SumeragiFinalityProof;
    let input = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let archive = std::path::PathBuf::from(input("TAIRA_REAL_ARCHIVE"));
    let last: u64 = input("TAIRA_REAL_HEIGHT").parse().unwrap();
    let (mut previous, mut committed) = (None, Vec::new());
    for height in 1..=last {
        let bytes = std::fs::read(archive.join(format!("{height}.norito"))).unwrap();
        let limits = norito::canonical_decode_limits(bytes.len());
        let proof: SumeragiFinalityProof =
            norito::decode_canonical_with_limits(&bytes, limits).unwrap();
        let header = &proof.block_header;
        assert_eq!(header.height().get(), height);
        assert_eq!(header.prev_block_hash(), previous, "parent of {height}");
        previous = Some(header.hash());
        if header.da_commitments_hash().is_some() || header.da_pin_intents_hash().is_some() {
            committed.push(height);
        }
    }
    eprintln!("{last} headers read, with a DA commitment: {committed:?}");
    assert!(committed.is_empty());
}

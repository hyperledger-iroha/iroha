//! DA index hydration on the original Taira archive and a certificate-approved prefix.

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
fn adopted_checkpoint_da_hydrates_only_the_authenticated_suffix() {
    use crate::{
        state::native_execution_tip::adoption_fixture,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_data_model::{
        da::{
            commitment::{DaCommitmentRecord, DaProofScheme},
            types::{BlobDigest, StorageTicketId},
        },
        sorafs::pin_registry::ManifestDigest,
    };
    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    let certificate = adoption_fixture::certificate(&chain);
    let record = certificate.record;
    let approval = certificate
        .verify(record.network, &record.id().unwrap())
        .unwrap();
    chain.commit(Vec::new());
    chain.kura().install_verified_adoption(approval).unwrap();
    let state = chain.state();
    let mut hashes: Vec<_> = state.block_hashes.view().iter().copied().collect();
    assert_eq!(hashes.len(), 4);
    assert_eq!(state.archived_heights_without_da(&hashes).unwrap(), 3);

    // A cursor from the predecessor installation has no authority to introduce an
    // unsigned commitment when the entire approved prefix has no DA hashes.
    let nexus = state.nexus_snapshot();
    let mut journal =
        DaShardCursorJournal::new(&nexus.lane_config, state.da_shard_cursor_journal_path());
    let stale = DaCommitmentRecord::new(
        LaneId::SINGLE,
        1,
        1,
        BlobDigest::new([1; 32]),
        ManifestDigest::new([2; 32]),
        DaProofScheme::SorafsPorBlake3,
        BlobDigest::new([3; 32]),
        None,
        Default::default(),
        StorageTicketId::new([4; 32]),
        iroha_crypto::Signature::try_from_bytes(&[0x11; 64]).unwrap(),
    );
    journal.record_commitment(record.height, &stale).unwrap();
    journal.persist().unwrap();
    state.rewind_da_indexes_to_height(record.height).unwrap();
    assert!(state.da_shard_cursors.read().is_empty());
    state
        .rewind_da_indexes_to_height(record.height + 1)
        .unwrap();
    assert!(state.da_indexes_ready_for_proposal());

    // A changed State and a changed durable journal cannot agree with each other
    // in place of the approved intermediate header.
    hashes[1] = hashes[0];
    replace_archived_hash(chain.kura(), 2, hashes[1]);
    for error in [
        state.archived_heights_without_da(&hashes).unwrap_err(),
        state
            .rewind_da_indexes_to_height(record.height + 1)
            .unwrap_err(),
    ] {
        assert!(matches!(
            error,
            DaIndexHydrationError::Completed(DaIndexHydrationFailure::BlockHashMismatch {
                height, ..
            }) if height.get() == 2
        ));
    }
}

#[test]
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

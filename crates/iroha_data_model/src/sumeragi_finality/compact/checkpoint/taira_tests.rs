//! The compact reader of the original Taira network above a synthetic cut.
//!
//! The certified genesis epoch of the public originals is longer than the synthetic epochs, so
//! an encoded record would be refused for its bounds. These tests use the steps behind them.

use super::*;
use crate::sumeragi_finality::{
    taira_history::checkpoint_root::TairaCheckpointRootV1,
    test_fixtures::taira_cut::{LAST_ARCHIVED, SETTLING, TairaCutFixture, retained},
};

fn certificate(fixture: &TairaCutFixture, height: u64) -> SumeragiCommitCertificateV1 {
    SumeragiCommitCertificateV1::from_proof(fixture.proof(height)).unwrap()
}

/// The epoch that signs a current block.
fn epoch(fixture: &TairaCutFixture, height: u64) -> ValidatorEpochContextV1 {
    let native = fixture.walked(height);
    native.decisions[&height].schedule.current.clone()
}

fn record(
    native: &SumeragiFinalityVerifier,
    selected: ValidatorEpochContextV1,
) -> SumeragiCommitCheckpointV1 {
    SumeragiCommitCheckpointV1 {
        genesis_hash: native.restart_genesis_hash().unwrap(),
        network: native.initial_epoch().network_id,
        chain: native.chain_id().into(),
        instance: native.instance(),
        initial: native.initial_epoch().clone(),
        selected,
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_root_supplies_the_election_that_no_client_can_read() {
    let fixture = TairaCutFixture::new("compact election", SETTLING + 1);
    let native = fixture.start();
    let record = record(&native, epoch(&fixture, LAST_ARCHIVED + 1));
    let plain = SumeragiCommitVerifierV1::from_checked_epoch(&record);
    let installed = SumeragiCommitVerifierV1::new(&native).unwrap();
    for (mut reader, crosses) in [
        (plain.clone(), false),
        (plain.clone().with_archived_election(&native), true),
        // The same epoch, restored from a local record beside the installed reader.
        (plain.with_installed_election(&installed), true),
        // The direct route from the verifier always had it.
        (installed, true),
    ] {
        reader
            .verify(&certificate(&fixture, LAST_ARCHIVED + 1))
            .unwrap();
        let settled = reader.verify(&certificate(&fixture, SETTLING));
        assert_eq!(settled.is_ok(), crosses);
        let next = reader.verify(&certificate(&fixture, SETTLING + 1));
        assert_eq!(next.is_ok(), crosses);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_root_adds_no_election_to_another_epoch() {
    let fixture = TairaCutFixture::new("compact other epoch", SETTLING + 1);
    let native = fixture.start();
    let record = record(&native, epoch(&fixture, SETTLING + 1));
    let reader = SumeragiCommitVerifierV1::from_checked_epoch(&record);
    let installed = SumeragiCommitVerifierV1::new(&native).unwrap();
    assert!(!installed.selections.is_empty());
    for reader in [
        reader.clone().with_archived_election(&native),
        reader.with_installed_election(&installed),
    ] {
        assert!(reader.selections.is_empty());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_local_record_must_continue_the_epochs_behind_the_pinned_boundary() {
    let fixture = TairaCutFixture::new("compact record", SETTLING + 4);
    let native = fixture.start();
    let reader = SumeragiCommitVerifierV1::new(&native).unwrap();
    let archived = epoch(&fixture, LAST_ARCHIVED + 1);
    let elected = epoch(&fixture, SETTLING + 1);
    assert!(reader.continues_installed_epochs(&archived));
    assert!(reader.continues_installed_epochs(&elected));
    let mut other = archived.clone();
    other.leader_seed[0] ^= 1;
    assert!(!reader.continues_installed_epochs(&other));
    let mut overlapping = elected.clone();
    overlapping.authorization.first_height = SETTLING;
    assert!(!reader.continues_installed_epochs(&overlapping));

    // A reader installed later refuses the older record. The other entry opens that one.
    let later = SumeragiCommitVerifierV1::new(&fixture.walked(SETTLING + 4)).unwrap();
    assert!(later.continues_installed_epochs(&elected));
    assert!(!later.continues_installed_epochs(&archived));

    // The public entry refuses a well-formed record of another continuation by name.
    let invented = retained(native.initial_epoch(), 3, [9; 32]);
    let error = reader
        .restore_trusted_local_epoch(&record(&native, invented))
        .unwrap_err();
    assert!(
        error.to_string().contains("leaves the installed epochs"),
        "{error}"
    );
}

/// The epoch of the first current block follows from the pinned boundary. So a local record
/// with another one is wrong, whoever stored it.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_record_cannot_change_the_epoch_that_the_boundary_fixes() {
    let fixture = TairaCutFixture::new("compact fixed epoch", LAST_ARCHIVED + 1);
    // The synthetic epoch of A overlaps the long genesis epoch of the public originals, and no
    // record of it is well formed. This one follows the genesis epoch. No block is read here.
    let start = fixture.start();
    let fixed = retained(start.initial_epoch(), 3600, [7; 32]);
    let mut schedule = start.decisions[&LAST_ARCHIVED].schedule.clone();
    schedule.current = fixed.clone();
    fixture
        .boundary()
        .use_test_committee_for_checkpoints(schedule);
    let frame = start.taira_current_root().unwrap().frame().to_vec();
    let native = TairaCheckpointRootV1::decode(&frame)
        .unwrap()
        .into_verifier(fixture.boundary(), frame)
        .unwrap();
    assert_eq!(
        native.taira_current_root().unwrap().first_current_epoch(),
        &fixed
    );
    let restore = |selected| {
        SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint(&record(&native, selected), &native)
    };
    restore(fixed.clone()).unwrap();
    let later = retained(&fixed, 3600, [8; 32]);
    restore(later).unwrap();
    // Another draw, and an epoch that ends elsewhere. Both are well formed.
    for changed in [
        retained(start.initial_epoch(), 3600, [9; 32]),
        retained(start.initial_epoch(), 3601, [7; 32]),
    ] {
        let error = restore(changed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("changes the epoch that signs above the Taira archive"),
            "{error}"
        );
    }
}

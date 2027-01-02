//! What may be signed, and what the makers of a network may never do twice.

use std::collections::BTreeSet;

use iroha_core::sumeragi::finality::outbound::OutboundSignerV1;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{NetworkId, isi::sccp::InitializeSccpV1, sccp::params::SccpParametersV1};

use super::*;
use crate::custody::test_support::{PrivateTempDir, private_tempdir};

struct Fixture {
    root: PrivateTempDir,
    seats: Vec<OutboundSeat>,
    rows: Vec<SccpOutboundSeatV1>,
}

impl Fixture {
    fn new() -> Self {
        let root = private_tempdir().unwrap();
        let seats = (0_u8..4)
            .map(|index| OutboundSeat {
                validator: KeyPair::from_seed(vec![index + 1; 32], Algorithm::MlDsa)
                    .public_key()
                    .clone(),
                folder: root.path().join(format!("peer{index}/sccp-outbound")),
            })
            .collect::<Vec<_>>();
        let rows = enroll_seats(&seats, None).unwrap();
        Self { root, seats, rows }
    }

    fn judge(&self, rows: &[SccpOutboundSeatV1]) -> Result<(), String> {
        judge(&[row_instruction(rows)], &self.seats)
    }
}

fn judge(instructions: &[InstructionBox], seats: &[OutboundSeat]) -> Result<(), String> {
    require_signed_seats(instructions.iter(), seats).map_err(|error| format!("{error:#}"))
}

fn row_instruction(rows: &[SccpOutboundSeatV1]) -> InstructionBox {
    SetParameter::new(Parameter::Custom(custom_parameter(rows.to_vec()).unwrap())).into()
}

fn initialization() -> InstructionBox {
    InitializeSccpV1 {
        parameters: SccpParametersV1::taira_genesis(),
        reset_nonce: [7; 32],
    }
    .into()
}

#[track_caller]
fn refused(verdict: Result<(), String>, reason: &str) {
    let error = verdict.expect_err("the genesis must not be signed");
    assert!(error.contains(reason), "{error}");
}

#[test]
fn four_seats_have_four_keys_that_nobody_makes_again() {
    let fixture = Fixture::new();
    assert_eq!(fixture.judge(&fixture.rows), Ok(()));
    let keys: BTreeSet<_> = fixture.rows.iter().map(|row| row.key).collect();
    assert_eq!(keys.len(), 4);
    for (seat, row) in fixture.seats.iter().zip(&fixture.rows) {
        let public = seat
            .folder
            .parent()
            .unwrap()
            .join("sccp-outbound.public.json");
        let public = std::fs::read_to_string(public).unwrap();
        let public: norito::json::Value = norito::json::from_str(&public).unwrap();
        let public = public.as_object().unwrap();
        let signed = norito::json::to_value(row).unwrap();
        assert_eq!(public.len(), 2);
        for name in ["validator", "key"] {
            assert_eq!(public[name], signed[name], "{name}");
        }
    }

    let key_file = fixture.seats[0].folder.join("outbound.key");
    let original = std::fs::read(&key_file).unwrap();
    assert!(enroll_seats(&fixture.seats, None).is_err());
    assert!(enroll_seats(&fixture.seats, Some(b"a seed")).is_err());
    assert_eq!(std::fs::read(&key_file).unwrap(), original);
    assert_eq!(fixture.judge(&fixture.rows), Ok(()));
    crate::custody::validate_private_tree(fixture.root.path(), &[]).unwrap();
}

#[test]
fn a_seed_gives_the_same_keys_and_none_of_another_role() {
    let rows = |seed: &[u8]| {
        let root = private_tempdir().unwrap();
        let mut seats = Fixture::new().seats;
        for (index, seat) in seats.iter_mut().enumerate() {
            seat.folder = root.path().join(format!("peer{index}/sccp-outbound"));
        }
        enroll_seats(&seats, Some(seed)).unwrap()
    };
    let seeded = rows(b"one");
    assert_eq!(seeded, rows(b"one"));
    assert_ne!(seeded, rows(b"two"));
    let (consensus, ..) = crate::localnet::generate_validator_key_pair(
        Algorithm::BlsNormal,
        Some(b"one"),
        &0_u16.to_be_bytes(),
    )
    .unwrap();
    assert!(seeded.iter().all(|row| consensus.to_bytes().1 != row.key));
}

#[test]
fn a_row_of_another_key_or_validator_is_refused_before_signing() {
    let fixture = Fixture::new();
    // The same validators with other keys.
    let other = {
        let root = private_tempdir().unwrap();
        let mut seats = fixture.seats.clone();
        for (index, seat) in seats.iter_mut().enumerate() {
            seat.folder = root.path().join(format!("peer{index}/sccp-outbound"));
        }
        enroll_seats(&seats, None).unwrap()
    };
    let mut one_wrong = fixture.rows.clone();
    one_wrong[2] = other[2].clone();
    refused(fixture.judge(&one_wrong), "holds another key");

    // Two folders change their places.
    let mut seats = fixture.seats.clone();
    let folder = seats[0].folder.clone();
    seats[0].folder = core::mem::replace(&mut seats[1].folder, folder);
    refused(
        judge(&[row_instruction(&fixture.rows)], &seats),
        "of validator 0",
    );

    let stranger = KeyPair::from_seed(vec![9; 32], Algorithm::MlDsa);
    let mut foreign = fixture.rows.clone();
    foreign[3].validator = PeerId::new(stranger.public_key().clone());
    refused(fixture.judge(&foreign), "validator 3 has no SCCP seat");
    refused(
        judge(&[row_instruction(&fixture.rows)], &fixture.seats[..3]),
        "4 SCCP seats for 3 validators",
    );
    refused(judge(&[], &fixture.seats), "binds no BLS keys");

    std::fs::remove_file(fixture.seats[1].folder.join("outbound.key")).unwrap();
    refused(fixture.judge(&fixture.rows), "of validator 1");
}

#[test]
fn a_folder_of_an_earlier_network_is_refused() {
    let fixture = Fixture::new();
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([1])));
    let seat = &fixture.seats[1];
    drop(OutboundSignerV1::open(&seat.folder, network, &seat.validator).unwrap());
    refused(fixture.judge(&fixture.rows), "of validator 1");
}

#[test]
fn the_seats_stand_once_and_before_the_sccp_initialization() {
    let fixture = Fixture::new();
    let seats = row_instruction(&fixture.rows);
    assert_eq!(
        judge(&[seats.clone(), initialization()], &fixture.seats),
        Ok(())
    );
    refused(
        judge(&[initialization(), seats.clone()], &fixture.seats),
        "must stand before the SCCP initialization",
    );
    refused(judge(&[seats.clone(), seats], &fixture.seats), "twice");
}

#[test]
fn a_committee_that_votes_with_bls_needs_no_seats() {
    let root = private_tempdir().unwrap();
    let seats = [OutboundSeat {
        validator: KeyPair::from_seed(vec![1; 32], Algorithm::BlsNormal)
            .public_key()
            .clone(),
        folder: root.path().join("none"),
    }];
    assert_eq!(judge(&[initialization()], &seats), Ok(()));
    assert!(enroll_seats(&seats, None).is_err());
}

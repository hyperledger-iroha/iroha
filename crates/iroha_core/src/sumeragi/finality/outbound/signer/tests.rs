//! One value per height and key, across interruptions and restarts.

use iroha_crypto::{Hash, HashOf};

use super::{
    super::tests::{made_up, raw},
    *,
};
use crate::smartcontracts::isi::sccp::forgery::tests::keys as seat_keys;

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed])))
}

fn validator(seed: u8) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
        .public_key()
        .clone()
}

fn none(_: u64) -> Result<bool> {
    Ok(false)
}

struct Seat {
    _root: tempfile::TempDir,
    path: std::path::PathBuf,
    keys: Vec<KeyPair>,
}

impl Seat {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("outbound");
        let keys = seat_keys();
        enroll(&path, &validator(1), &keys[2]).unwrap();
        Self {
            _root: root,
            path,
            keys,
        }
    }

    fn open(&self) -> OutboundSignerV1 {
        OutboundSignerV1::open(&self.path, network(1), &validator(1)).unwrap()
    }

    fn block(&self, height: u64) -> OutboundBlockV1 {
        made_up(height, 1, &self.keys)
    }
}

#[test]
fn a_seat_signs_its_own_position_of_each_block() {
    let seat = Seat::new();
    let signer = seat.open();
    assert_eq!(*signer.key(), raw(&seat.keys[2]));
    let blocks = [seat.block(2), seat.block(3)];
    let shares = signer.sign(&none, &[&blocks[0], &blocks[1]]).unwrap();
    for (share, block) in shares.iter().zip(&blocks) {
        assert_eq!(share.position, 2);
        assert!(block.accepts(share));
    }
    assert_eq!(signer.last().unwrap(), 3);
    assert_eq!(signer.open_heights().unwrap(), [2, 3]);
    let foreign = made_up(4, 1, &seat.keys[..2]);
    assert!(matches!(
        signer.sign(&none, &[&foreign]),
        Err(OutboundErrorV1::Identity)
    ));
    assert_eq!(signer.last().unwrap(), 3);
}

/// R3: an interruption between the record and the signature permits only the same value.
#[test]
fn a_restarted_seat_signs_only_the_recorded_value_again() {
    let seat = Seat::new();
    let signer = seat.open();
    let block = seat.block(5);
    let statement = StatementV1 {
        height: 5,
        digest: block.digest(),
    };
    let mut record = signer.record.lock().unwrap().clone();
    record
        .reserve(&signer.directory, &none, &[statement])
        .unwrap();
    // Stop here, before any signature exists.
    drop(signer);
    let signer = seat.open();
    let other = made_up(5, 2, &seat.keys);
    assert!(
        matches!(
            signer.sign(&none, &[&other]),
            Err(OutboundErrorV1::Conflict(5))
        ),
        "R3 must refuse another value for a recorded height"
    );
    assert!(matches!(
        signer.sign(&none, &[&seat.block(4)]),
        Err(OutboundErrorV1::Conflict(4))
    ));
    let first = signer.sign(&none, &[&block]).unwrap();
    drop(signer);
    assert_eq!(seat.open().sign(&none, &[&block]).unwrap(), first);
}

/// R3: one conflicting block refuses the batch before anything is recorded or signed.
#[test]
fn a_batch_with_a_conflict_records_and_signs_nothing() {
    let seat = Seat::new();
    let signer = seat.open();
    signer.sign(&none, &[&seat.block(5)]).unwrap();
    let (next, other) = (seat.block(6), made_up(5, 2, &seat.keys));
    for batch in [[&next, &other], [&next, &next]] {
        assert!(matches!(
            signer.sign(&none, &batch),
            Err(OutboundErrorV1::Conflict(_))
        ));
    }
    assert_eq!(signer.last().unwrap(), 5);
    assert_eq!(RecordV1::read(&signer.directory).unwrap().last, 5);
}

#[test]
fn a_certified_height_leaves_the_record_and_is_never_signed_anew() {
    let seat = Seat::new();
    let signer = seat.open();
    signer
        .sign(&none, &[&seat.block(2), &seat.block(3)])
        .unwrap();
    signer
        .sign(&|height| Ok(height == 2), &[&seat.block(4)])
        .unwrap();
    assert_eq!(signer.open_heights().unwrap(), [3, 4]);
    assert!(matches!(
        signer.sign(&none, &[&seat.block(2)]),
        Err(OutboundErrorV1::Conflict(2))
    ));
    signer.sign(&none, &[&seat.block(3)]).unwrap();
}

#[test]
fn signing_pauses_while_too_many_heights_wait_and_then_goes_on() {
    let seat = Seat::new();
    let signer = seat.open();
    let waiting = u64::try_from(MAX_OPEN).unwrap();
    let statements: Vec<_> = (2..waiting + 2)
        .map(|height| StatementV1 {
            height,
            digest: [1; 32],
        })
        .collect();
    signer
        .record
        .lock()
        .unwrap()
        .reserve(&signer.directory, &none, &statements)
        .unwrap();
    let next = seat.block(waiting + 2);
    assert!(matches!(
        signer.sign(&none, &[&next]),
        Err(OutboundErrorV1::Backlog)
    ));
    assert_eq!(signer.last().unwrap(), waiting + 1);
    signer.sign(&|height| Ok(height == 2), &[&next]).unwrap();
    let too_many = vec![&next; MAX_BATCH + 1];
    assert!(signer.sign(&none, &too_many).is_err());
}

#[test]
fn the_folder_belongs_to_one_validator_one_network_and_one_writer() {
    let seat = Seat::new();
    let owner = seat.open();
    assert!(matches!(
        OutboundSignerV1::open(&seat.path, network(1), &validator(1)),
        Err(OutboundErrorV1::Storage(_))
    ));
    drop(owner);
    assert!(matches!(
        OutboundSignerV1::open(&seat.path, network(2), &validator(1)),
        Err(OutboundErrorV1::Network)
    ));
    assert!(matches!(
        OutboundSignerV1::open(&seat.path, network(1), &validator(2)),
        Err(OutboundErrorV1::Identity)
    ));
    assert!(enroll(&seat.path, &validator(1), &seat.keys[2]).is_err());
}

#[test]
fn the_author_of_a_genesis_reads_an_unused_folder_and_binds_it_to_nothing() {
    let seat = Seat::new();
    for _ in 0..2 {
        assert_eq!(
            enrolled_key(&seat.path, &validator(1)).unwrap(),
            raw(&seat.keys[2])
        );
    }
    assert!(matches!(
        enrolled_key(&seat.path, &validator(2)),
        Err(OutboundErrorV1::Identity)
    ));
    // The first start of any network is still free; a second network finds the folder used.
    drop(OutboundSignerV1::open(&seat.path, network(2), &validator(1)).unwrap());
    assert!(matches!(
        enrolled_key(&seat.path, &validator(1)),
        Err(OutboundErrorV1::Network)
    ));
}

#[test]
fn nothing_missing_or_damaged_is_made_again() {
    for name in [KEY_FILE, RECORD, OWNER] {
        let seat = Seat::new();
        drop(seat.open());
        let directory = PrivateDirectory::open(&seat.path).unwrap();
        assert!(directory.remove_private(name).unwrap());
        assert!(
            OutboundSignerV1::open(&seat.path, network(1), &validator(1)).is_err(),
            "{name}"
        );
        assert!(
            enroll(&seat.path, &validator(1), &seat.keys[2]).is_err(),
            "{name}"
        );
    }
    let seat = Seat::new();
    let signer = seat.open();
    signer
        .directory
        .write_atomic(RECORD, b"cut short", PublishMode::Replace)
        .unwrap();
    assert!(matches!(
        signer.sign(&none, &[&seat.block(2)]),
        Err(OutboundErrorV1::Record)
    ));
}

#[test]
fn another_key_in_the_file_is_refused() {
    let seat = Seat::new();
    let directory = PrivateDirectory::open(&seat.path).unwrap();
    let other = ExposedPrivateKey(seat.keys[1].private_key().clone())
        .try_to_multihash_string()
        .unwrap();
    for text in [other.as_str(), "no key"] {
        directory
            .write_atomic(KEY_FILE, text.as_bytes(), PublishMode::Replace)
            .unwrap();
        assert!(matches!(
            OutboundSignerV1::open(&seat.path, network(1), &validator(1)),
            Err(OutboundErrorV1::Identity)
        ));
    }
}

#[test]
fn only_a_bls_key_for_an_ml_dsa_validator_is_enrolled() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("outbound");
    let bls = seat_keys().remove(0);
    let ml_dsa = KeyPair::from_seed(vec![3; 32], Algorithm::MlDsa);
    assert!(enroll(&path, bls.public_key(), &bls).is_err());
    assert!(enroll(&path, ml_dsa.public_key(), &ml_dsa).is_err());
    assert!(!path.exists());
    enroll(&path, ml_dsa.public_key(), &bls).unwrap();
}

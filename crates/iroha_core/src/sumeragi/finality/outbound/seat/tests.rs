//! What ends the use of a signer, and what ends the seat.

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_fs::PrivateDirectory;

use super::{
    super::{
        enroll,
        tests::{made_up, raw},
    },
    *,
};
use crate::smartcontracts::isi::sccp::forgery::tests::keys as seat_keys;

const LOCK: &str = "outbound.lock";

struct Fixture {
    _root: tempfile::TempDir,
    folder: PathBuf,
    network: NetworkId,
    validator: PublicKey,
    keys: Vec<KeyPair>,
    now: Instant,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("outbound");
        let validator = KeyPair::from_seed(vec![1; 32], Algorithm::MlDsa)
            .public_key()
            .clone();
        let keys = seat_keys();
        enroll(&folder, &validator, &keys[2]).unwrap();
        Self {
            _root: root,
            folder,
            network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([1]))),
            validator,
            keys,
            now: Instant::now(),
        }
    }

    fn seat(&self, key: usize) -> Seat {
        Seat::new(
            self.folder.clone(),
            self.network,
            self.validator.clone(),
            raw(&self.keys[key]),
            self.now,
        )
    }
}

#[test]
fn a_passing_storage_failure_costs_a_pause_and_not_the_seat() {
    let fixture = Fixture::new();
    let none = |_| Ok(false);
    let mut now = fixture.now;
    let mut seat = fixture.seat(2);
    let writer =
        OutboundSignerV1::open(&fixture.folder, fixture.network, &fixture.validator).unwrap();
    assert!(seat.open(now).is_none(), "another writer holds the folder");
    drop(writer);
    assert!(seat.open(now).is_none(), "the pause is not over");
    now += FIRST_PAUSE;
    let signer = seat
        .open(now)
        .expect("a passing storage failure must not end the seat");
    seat.worked();
    let blocks = [2, 3].map(|height| made_up(height, 1, &fixture.keys));
    let first = signer.sign(&none, &[&blocks[0]]).unwrap();

    // The same in the middle of the work: the lock of the folder is gone for a moment.
    let directory = PrivateDirectory::open(&fixture.folder).unwrap();
    assert!(directory.remove_private(LOCK).unwrap());
    let error = signer.sign(&none, &[&blocks[1]]).unwrap_err();
    assert!(matches!(error, OutboundErrorV1::Storage(_)), "{error}");
    seat.failed(&error, now);
    drop(signer);
    drop(directory.create_lock(LOCK).unwrap());
    now += FIRST_PAUSE;
    let signer = seat
        .open(now)
        .expect("a passing storage failure must not end the seat");
    let both = signer.sign(&none, &[&blocks[0], &blocks[1]]).unwrap();
    assert_eq!(both[0], first[0], "the record kept the signed value");
    drop(signer);

    // A failure that stays is tried less and less often.
    let mut pauses = Vec::new();
    seat.worked();
    for _ in 0..8 {
        seat.failed(
            &OutboundErrorV1::Storage(std::io::ErrorKind::StorageFull.into()),
            now,
        );
        pauses.push(seat.open_at.unwrap() - now);
    }
    assert_eq!(pauses[0], FIRST_PAUSE);
    assert_eq!(pauses[1], FIRST_PAUSE * 2);
    assert_eq!(pauses[7], LONGEST_PAUSE);
}

#[test]
fn a_record_or_key_that_does_not_fit_ends_signing() {
    let fixture = Fixture::new();
    let later = fixture.now + LONGEST_PAUSE * 60;
    for error in [
        OutboundErrorV1::Conflict(3),
        OutboundErrorV1::Record,
        OutboundErrorV1::Identity,
        OutboundErrorV1::Network,
    ] {
        let mut seat = fixture.seat(2);
        seat.failed(&error, fixture.now);
        assert!(seat.open(later).is_none(), "{error}");
    }
    // The folder is good, but genesis binds another key to this validator.
    let mut seat = fixture.seat(1);
    assert!(seat.open(fixture.now).is_none());
    assert!(seat.open(later).is_none());
    assert!(fixture.seat(2).open(fixture.now).is_some());
}

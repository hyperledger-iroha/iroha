//! Certificates across restarts, torn writes and foreign files.

use std::os::unix::fs::FileExt as _;

use iroha_crypto::{Hash, HashOf};

use super::*;

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed])))
}

/// The store keeps what was checked before; these tests read no signature.
fn certified(height: u64, seed: u8) -> SettledV1 {
    SettledV1::Certified(CheckedAggregateV1(OutboundAggregateV1 {
        height,
        signers: 0b0111,
        signature: [seed; 96],
    }))
}

fn raw_file(path: &Path) -> File {
    File::options()
        .read(true)
        .write(true)
        .open(path.join(FILE))
        .unwrap()
}

#[test]
fn settled_heights_survive_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("outbound");
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    assert_eq!(store.complete().unwrap(), 1);
    assert_eq!(store.latest(5).unwrap(), None);
    store
        .settle(&[certified(2, 2), SettledV1::Exempt(3), certified(5, 5)])
        .unwrap();
    for _ in 0..2 {
        assert_eq!(store.complete().unwrap(), 3, "height 4 is open");
        assert_eq!(store.latest(5).unwrap(), Some(5));
    }
    // An older view never names a certificate above its own tip.
    assert_eq!(store.latest(4).unwrap(), Some(2));
    assert_eq!(
        store.latest(3).unwrap(),
        Some(3),
        "its tip needs no aggregate"
    );
    assert_eq!(store.latest(9).unwrap(), Some(5));
    drop(store);
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    assert_eq!(store.complete().unwrap(), 3);
    assert_eq!(store.latest(5).unwrap(), Some(5));
    assert_eq!(store.aggregate(2).unwrap().unwrap().signature, [2; 96]);
    assert_eq!(store.aggregate(3).unwrap(), None);
    assert!(store.is_settled(3).unwrap());
    assert!(!store.is_settled(4).unwrap());
    assert!(!store.is_settled(u64::MAX).unwrap());
    store.settle(&[certified(4, 4)]).unwrap();
    assert_eq!(store.complete().unwrap(), 5);
}

#[test]
fn a_height_keeps_its_first_certificate() {
    let root = tempfile::tempdir().unwrap();
    let store = OutboundStoreV1::open(&root.path().join("outbound"), network(1)).unwrap();
    store.settle(&[certified(2, 2)]).unwrap();
    store.settle(&[certified(2, 9)]).unwrap();
    assert_eq!(store.aggregate(2).unwrap().unwrap().signature, [2; 96]);
    assert!(store.settle(&[SettledV1::Exempt(1)]).is_err());
}

#[test]
fn a_damaged_or_torn_slot_is_an_absent_one() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("outbound");
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    store
        .settle(&[certified(2, 2), certified(3, 3), certified(4, 4)])
        .unwrap();
    drop(store);
    let file = raw_file(&path);
    file.write_all_at(&[0xff], 3 * SLOT_U64 + 20).unwrap();
    file.set_len(4 * SLOT_U64 + 50).unwrap();
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    assert_eq!(store.complete().unwrap(), 2);
    assert_eq!(store.latest(4).unwrap(), Some(2));
    assert_eq!(store.aggregate(3).unwrap(), None);
    assert_eq!(store.aggregate(4).unwrap(), None);
    // A valid slot at the offset of another height is no certificate of that height.
    let mut moved = [0; SLOT];
    file.read_exact_at(&mut moved, 2 * SLOT_U64).unwrap();
    file.write_all_at(&moved, 3 * SLOT_U64).unwrap();
    assert_eq!(store.aggregate(3).unwrap(), None);
    store.settle(&[certified(3, 3), certified(4, 4)]).unwrap();
    assert_eq!(store.complete().unwrap(), 4);
    assert_eq!(store.latest(4).unwrap(), Some(4));
}

#[test]
fn a_file_has_one_writer_and_one_network() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("outbound");
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    store.settle(&[certified(2, 2)]).unwrap();
    assert!(matches!(
        OutboundStoreV1::open(&path, network(1)),
        Err(OutboundErrorV1::Storage(_))
    ));
    drop(store);
    assert!(matches!(
        OutboundStoreV1::open(&path, network(2)),
        Err(OutboundErrorV1::Network)
    ));
    let file = raw_file(&path);
    file.write_all_at(&[0xff], 20).unwrap();
    assert!(matches!(
        OutboundStoreV1::open(&path, network(1)),
        Err(OutboundErrorV1::Record)
    ));
    // Only the very first write may be cut short.
    file.set_len(60).unwrap();
    drop(file);
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    assert_eq!(store.complete().unwrap(), 1);
}

#[test]
fn a_restart_resumes_at_the_mark_and_finds_later_certificates() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("outbound");
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    let end = MARK_INTERVAL + 10;
    let heights: Vec<_> = (2..=end).map(|height| certified(height, 1)).collect();
    for batch in heights.chunks(64) {
        store.settle(batch).unwrap();
    }
    store.settle(&[certified(end + 5, 1)]).unwrap();
    drop(store);
    // Below the mark nothing is read again, so this damage stays unseen until it is asked for.
    raw_file(&path)
        .write_all_at(&[0xff], 7 * SLOT_U64 + 20)
        .unwrap();
    let store = OutboundStoreV1::open(&path, network(1)).unwrap();
    assert_eq!(store.complete().unwrap(), end);
    assert_eq!(store.latest(end + 5).unwrap(), Some(end + 5));
    assert!(!store.is_settled(7).unwrap());
    assert_eq!(store.damaged().unwrap(), None);
    assert_eq!(store.aggregate(7).unwrap(), None);
    assert_eq!(store.damaged().unwrap(), Some(7));
    store.settle(&[certified(7, 1)]).unwrap();
    assert_eq!(store.damaged().unwrap(), None);
    assert_eq!(store.aggregate(7).unwrap().unwrap().signature, [1; 96]);
}

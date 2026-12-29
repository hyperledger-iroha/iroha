//! Every fixture was written by the predecessor release's own encoder, with test keys.
//! `fixtures/README.md` states how.

use super::*;
use crate::{
    crypto::{CertError, Verifier},
    testing::{FakeCrypto, FakeValidators, TEST_EPOCH},
};

const I: Hash32 = Hash32([0x11; 32]);

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("fixtures/fake-", $name, ".record")).as_slice()
    };
}

fn crypto() -> FakeCrypto {
    FakeCrypto::new()
}

fn key() -> PublicKey {
    FakeValidators::new(4, 7, None).key(0)
}

fn over(bytes: &[u8], tip: u64) -> Result<(Held, SafetyRecord), Refusal> {
    let (held, bytes) = take_over(&crypto(), &I, &key(), bytes, tip)?;
    Ok((held, SafetyRecord::decode(&crypto(), &bytes).unwrap()))
}

/// Change the frame of a fixture and give it a correct checksum again.
fn resealed(bytes: &[u8], change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut frame = bytes[..bytes.len() - 32].to_vec();
    change(&mut frame);
    let checksum = crypto().hash(&frame);
    frame.extend_from_slice(checksum.as_bytes());
    frame
}

/// Every record at the next height that may belong to a block, with what it holds.
fn in_progress() -> Vec<(&'static [u8], &'static str)> {
    vec![
        (fixture!("proposal-unsigned"), "height=5 proposal-view=0"),
        (fixture!("proposal-signed"), "height=5 proposal-view=0"),
        (fixture!("prepare-unsigned"), "height=5 prepare-view=2"),
        (fixture!("prepare-signed"), "height=5 prepare-view=2"),
        (
            fixture!("prepare-and-lock"),
            "height=5 prepare-view=2 lock-view=2",
        ),
        (fixture!("lock-only"), "height=5 lock-view=2"),
        (
            fixture!("timeout-with-prepare-qc"),
            "height=5 timeout-view=3 timeout-prepare-qc-view=2",
        ),
        (
            fixture!("timeout-certificate-with-prepare-qc"),
            "height=5 timeout-view=3 timeout-certificate-view=2 certificate-prepare-qc-view=1",
        ),
    ]
}

#[test]
fn an_idle_seat_continues_one_view_above_its_last_timeout() {
    for (bytes, tip, view) in [
        (fixture!("idle-first-seat-0"), 0, 36),
        (fixture!("idle-first-late"), 0, 174_714),
        (fixture!("idle-first-view-0"), 0, 0),
        (fixture!("idle-next"), 4, 36),
    ] {
        let old = read(&crypto(), &I, &key(), bytes).unwrap();
        let (held, new) = over(bytes, tip).unwrap();
        assert!(held.only_timeouts());
        assert_eq!((held.height, held.timeout), (tip + 1, Some(view)));
        let mut expected =
            SafetyRecord::fresh(I, old.epoch, key(), tip + 1, old.parent_commit_qc.clone());
        assert_eq!(old.parent_commit_qc.is_some(), tip > 0);
        expected.timeout = Some(RecordedTimeout {
            view: view + 1,
            high_pqc: None,
        });
        assert_eq!(new, expected);
        assert_eq!(new.resume_view(), view + 1);
    }
}

/// The generator certified block `22…22` with the result `33…33`. Both fields have the same
/// type, so a reader and a writer that swap them agree with each other. A real seat would then
/// halt, because its store holds another parent. Only the known values and the signatures of
/// the predecessor release show such a swap. `records.rs` in `iroha_core` asks the same of the
/// production suite.
#[test]
fn the_certificates_are_the_ones_that_three_predecessor_seats_signed() {
    let validators = FakeValidators::new(4, 7, None);
    let epoch = TEST_EPOCH.id;
    let verifier = Verifier::new(&validators.crypto, &I, &epoch, &validators.committee);
    let (block, result) = (Hash32([0x22; 32]), Hash32([0x33; 32]));
    let old = read(&crypto(), &I, &key(), fixture!("idle-next")).unwrap();
    let parent = old.parent_commit_qc.unwrap();
    assert_eq!(
        (parent.kind, parent.instance, parent.epoch),
        (VoteKind::Commit, I, epoch)
    );
    assert_eq!((parent.height, parent.view), (4, 0));
    assert_eq!((parent.block_hash, parent.result), (block, result));
    assert_eq!(parent.signers, Bitmap::from_indices(4, 0..3).unwrap());
    assert_eq!(verifier.verify_qc(&parent), Ok(()));
    let swapped = Qc {
        block_hash: result,
        result: block,
        ..parent.clone()
    };
    assert_eq!(verifier.verify_qc(&swapped), Err(CertError::BadSignature));
    assert_eq!(verifier.verify_tc(&old.high_tc.unwrap()), Ok(()));

    // Both directions carry this same certificate.
    let (_, current) = take_over(&crypto(), &I, &key(), fixture!("idle-next"), 4).unwrap();
    let (_, back) = give_back(&crypto(), &I, &key(), &current, 4).unwrap();
    let current = SafetyRecord::decode(&crypto(), &current).unwrap();
    assert_eq!(current.parent_commit_qc.as_ref(), Some(&parent));
    let back = read(&crypto(), &I, &key(), &back.unwrap()).unwrap();
    assert_eq!(back.parent_commit_qc, Some(parent));
}

#[test]
fn a_seat_that_signed_nothing_carries_nothing() {
    let (held, new) = over(fixture!("fresh-next"), 4).unwrap();
    assert_eq!(held.timeout, None);
    assert_eq!((new.height, new.timeout), (5, None));
}

#[test]
fn a_possible_block_at_the_next_height_is_refused_by_name_only() {
    for (bytes, text) in in_progress() {
        let refusal = over(bytes, 4).unwrap_err();
        let Refusal::BlockInProgress(held) = refusal else {
            panic!("{refusal}");
        };
        assert!(!held.only_timeouts());
        assert_eq!(held.to_string(), text);
        assert_eq!(
            refusal.to_string(),
            format!("a block may be in progress: {text}")
        );
    }
}

#[test]
fn a_record_at_or_below_the_tip_is_carried_whole_and_gives_no_reason_to_sign() {
    for (bytes, _) in in_progress() {
        for tip in [5, 6, 900] {
            let (held, new) = over(bytes, tip).unwrap();
            let mut old = read(&crypto(), &I, &key(), bytes).unwrap();
            old.proposal_signature = None;
            assert_eq!(new, old);
            assert_eq!(Held::of(&new), held);
            let plan = super::super::RestartPlan::classify(Some(new), tip);
            assert_eq!(plan, super::super::RestartPlan::Past);
        }
    }
}

#[test]
fn a_record_above_the_next_height_is_refused() {
    for tip in [0, 3] {
        for bytes in [fixture!("idle-next"), fixture!("fresh-next")] {
            assert!(matches!(
                over(bytes, tip),
                Err(Refusal::AboveNextHeight(Held { height: 5, .. }))
            ));
        }
    }
}

#[test]
fn only_exact_predecessor_bytes_are_read() {
    let good = fixture!("prepare-signed");
    let refused = |bytes: &[u8]| read(&crypto(), &I, &key(), bytes).unwrap_err();
    assert!(read(&crypto(), &I, &key(), good).is_ok());
    // Every single changed byte breaks the checksum, wherever it is.
    for index in 0..good.len() {
        let mut bytes = good.to_vec();
        bytes[index] ^= 1;
        assert_eq!(refused(&bytes), RecordError::Checksum, "byte {index}");
    }
    assert_eq!(refused(&good[..31]), RecordError::TooShort);
    assert_eq!(
        refused(&vec![0; MAX_RECORD_BYTES + 1]),
        RecordError::TooLarge
    );
    assert_eq!(refused(&good[..good.len() - 1]), RecordError::Checksum);
    // With a correct checksum, no changed frame gives another record.
    for index in 0..good.len() - 32 {
        let changed = resealed(good, |frame| frame[index] ^= 1);
        let result = read(&crypto(), &I, &key(), &changed);
        assert!(result.is_err(), "byte {index} changed the record silently");
    }
    let longer = resealed(good, |frame| frame.push(0));
    assert_eq!(refused(&longer), RecordError::Decode);
    // A current record is not a predecessor record, and the reverse.
    let (_, current) = take_over(&crypto(), &I, &key(), fixture!("idle-next"), 4).unwrap();
    assert!(read(&crypto(), &I, &key(), &current).is_err());
    assert!(SafetyRecord::decode(&crypto(), good).is_err());
}

#[test]
fn another_key_or_instance_is_refused() {
    let bytes = fixture!("idle-next");
    let other = FakeValidators::new(4, 7, None).key(1);
    assert_eq!(
        read(&crypto(), &I, &other, bytes),
        Err(RecordError::WrongKey)
    );
    assert_eq!(
        read(&crypto(), &Hash32([0x12; 32]), &key(), bytes),
        Err(RecordError::WrongInstance)
    );
}

#[test]
fn a_seat_in_the_last_view_is_refused() {
    let mut record = read(&crypto(), &I, &key(), fixture!("idle-next")).unwrap();
    record.high_tc = None;
    record.timeout.as_mut().unwrap().view = u64::MAX - 1;
    let current = record.encode(&crypto()).unwrap();
    let (_, bytes) = give_back(&crypto(), &I, &key(), &current, 4).unwrap();
    let refusal = over(&bytes.unwrap(), 4).unwrap_err();
    assert!(matches!(refusal, Refusal::LastView(held) if held.timeout == Some(u64::MAX)));
}

#[test]
fn giving_back_raises_the_timeout_one_view_above_all_reserved() {
    let (_, current) = take_over(&crypto(), &I, &key(), fixture!("idle-next"), 4).unwrap();
    let (held, back) = give_back(&crypto(), &I, &key(), &current, 4).unwrap();
    assert_eq!(held.timeout, Some(37));
    let raised = read(&crypto(), &I, &key(), back.as_deref().unwrap()).unwrap();
    assert_eq!((raised.height, raised.timeout_view()), (5, Some(38)));
    assert!(Held::of(&raised).only_timeouts() && raised.high_tc.is_none());
    // A second hand-over continues above both releases' signatures.
    let (held, again) = over(&back.unwrap(), 4).unwrap();
    assert_eq!((held.timeout, again.timeout_view()), (Some(38), Some(39)));
}

#[test]
fn giving_back_needs_a_later_view() {
    let (_, current) = over(fixture!("idle-next"), 4).unwrap();
    let mut record = current;
    record.timeout.as_mut().unwrap().view = u64::MAX;
    let bytes = record.encode(&crypto()).unwrap();
    assert!(matches!(
        give_back(&crypto(), &I, &key(), &bytes, 4).unwrap_err(),
        Refusal::LastView(_)
    ));
}

#[test]
fn giving_back_changes_nothing_when_nothing_was_signed_at_the_next_height() {
    let (_, current) = take_over(&crypto(), &I, &key(), fixture!("prepare-and-lock"), 5).unwrap();
    let (held, back) = give_back(&crypto(), &I, &key(), &current, 5).unwrap();
    assert_eq!((held.height, back), (5, None));
}

#[test]
fn giving_back_a_possible_block_is_refused() {
    for (bytes, text) in in_progress() {
        let record = read(&crypto(), &I, &key(), bytes).unwrap();
        // The certificate digests differ, so the old proposal signature no longer verifies.
        let mut record = SafetyRecord {
            proposal_signature: None,
            ..record
        };
        let refused = |record: &SafetyRecord| {
            give_back(&crypto(), &I, &key(), &record.encode(&crypto()).unwrap(), 4).unwrap_err()
        };
        let refusal = refused(&record);
        assert_eq!(
            refusal.to_string(),
            format!("a block may be in progress: {text}")
        );
        record.height = 7;
        record.parent_commit_qc = None;
        if Held::of(&record).timeout.is_none() && record.lock.is_none() {
            record.prepare_signature = None;
            assert!(matches!(refused(&record), Refusal::AboveNextHeight(_)));
        }
    }
}

#[test]
fn both_releases_sign_the_same_timeout_bytes() {
    use crate::crypto::Signer as _;
    let validators = FakeValidators::new(4, 7, None);
    let preimage = crate::preimage::tmo_preimage(&I, &crate::testing::TEST_EPOCH.id, 5, 36, None);
    let signature = validators.signer(0).sign(&preimage).unwrap();
    let old = include_bytes!("fixtures/fake-timeout-36.signature");
    assert_eq!(signature.as_bytes(), old);
}

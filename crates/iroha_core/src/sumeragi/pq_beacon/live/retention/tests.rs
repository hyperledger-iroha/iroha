//! Finished rounds leave custody bounded without permitting a second draw.
use super::*;
use iroha_data_model::sumeragi_finality::{
    pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};
use std::collections::BTreeMap;

const LENGTH: u64 = 4;

struct Fixture {
    _root: tempfile::TempDir,
    home: PrivateDirectory,
    inbox: Inbox,
    key: KeyPair,
    rounds: Vec<RoundV1>,
}

impl Fixture {
    /// One provisioned operator and consecutive boundaries of one signed committee.
    fn new(label: &str, count: u64) -> Self {
        let mut chain = NativeFinalityFixture::start_pq_beacon(label);
        let mut verifier = chain.verifier();
        let marker = [0x53; 48];
        let block = chain.block_with_submitted_work(chain.next_header());
        let certified = chain.certify_beacon_freeze(block, &marker);
        let tip = verifier.verify(&certified).unwrap();
        let instance = verifier.instance().0;
        let first = tip.commitment().schedule.current.clone();
        let rounds = (1..=count)
            .map(|index| {
                let mut epoch = first.clone();
                epoch.authorization.last_height = index * LENGTH;
                RoundV1::new(instance, &epoch).unwrap()
            })
            .collect();
        let root = tempfile::tempdir().unwrap();
        let home = PrivateDirectory::open_or_create(root.path().join("custody")).unwrap();
        provision(&home).unwrap();
        let public = |name: &str| PrivateDirectory::open_or_create(root.path().join(name)).unwrap();
        let inbox = Inbox::new(public("inbox"), public("archive"), false);
        Self {
            home,
            inbox,
            key: fixture::validators().remove(0),
            rounds,
            _root: root,
        }
    }

    fn open(&self, index: usize) -> Result<Participant, StorageError> {
        Participant::open(&self.home, &self.rounds[index], &self.key, 0)
    }

    /// Leave the public files of a completed round, including a losing proposal.
    fn publish(&self, index: usize, archived: bool) {
        let boundary = self.rounds[index].boundary();
        for (height, control) in [
            (boundary - 2, [1; 48]),
            (boundary - 2, [2; 48]),
            (boundary - 1, [3; 48]),
        ] {
            let control = ControlWitness::try_from_slice(&control).unwrap();
            self.inbox.retain(height, &control, b"checked").unwrap();
        }
        for height in [boundary - 2, boundary - 1] {
            publish_beacon(&self.inbox.input, height, b"frame").unwrap();
            if archived {
                publish_beacon(&self.inbox.archive, height, b"frame").unwrap();
            }
        }
    }

    fn retire(&self, current: usize) -> Result<(), StorageError> {
        retire(&self.home, &self.inbox, &self.rounds[current])
    }

    fn ledger(&self) -> Ledger {
        Ledger::read(&self.home).unwrap()
    }

    /// Exact private bytes whose names carry this round's slot.
    fn private(&self, index: usize) -> BTreeMap<String, Vec<u8>> {
        let slot = hex::encode(self.rounds[index].slot());
        let mut found = BTreeMap::new();
        for child in ["keys", "deliveries"] {
            let directory = self.home.open_child(child).unwrap();
            for name in names(&directory) {
                if name.contains(&slot) {
                    let bytes = directory.read(&name, 1024 * 1024).unwrap();
                    found.insert(format!("{child}/{name}"), bytes.to_vec());
                }
            }
        }
        found
    }

    fn staged(&self, index: usize) -> usize {
        let boundary = self.rounds[index].boundary();
        let heights = [boundary - 2, boundary - 1].map(|height| format!("-{height:020}"));
        names(&self.inbox.input)
            .iter()
            .filter(|name| heights.iter().any(|height| name.contains(height)))
            .count()
    }
}

/// Names only: a strict inventory would refuse the files that these tests link on purpose.
fn names(directory: &PrivateDirectory) -> Vec<String> {
    let names = directory.entries(4096).unwrap();
    names
        .into_iter()
        .map(|name| name.into_string().unwrap())
        .collect()
}

#[test]
fn finished_rounds_leave_only_the_current_and_previous_custody() {
    let fixture = Fixture::new("pq-retention-bounded", 5);
    let mut previous = BTreeMap::new();
    for current in 0..fixture.rounds.len() {
        fixture.retire(current).unwrap();
        let registration = fixture
            .open(current)
            .unwrap()
            .serve(0, REG)
            .unwrap()
            .clone();
        // The finished predecessor stays byte for byte. Everything older is gone.
        if current > 0 {
            assert_eq!(fixture.private(current - 1), previous);
            assert_eq!(fixture.staged(current - 1), 5);
        }
        for old in 0..current.saturating_sub(1) {
            assert!(fixture.private(old).is_empty(), "round {old} at {current}");
            assert_eq!(fixture.staged(old), 0);
        }
        assert_eq!(fixture.ledger().rounds.len(), current.min(1) + 1);
        // A restart in the same round restores the original identity.
        fixture.retire(current).unwrap();
        assert_eq!(
            fixture.open(current).unwrap().serve(0, REG),
            Some(&registration)
        );
        fixture.publish(current, true);
        previous = fixture.private(current);
        assert!(!previous.is_empty());
    }
    // Retirement never touches the certified originals.
    assert_eq!(
        names(&fixture.inbox.archive).len(),
        2 * fixture.rounds.len()
    );
}

#[test]
fn an_older_state_cannot_draw_again_for_a_retired_round() {
    let fixture = Fixture::new("pq-retention-floor", 4);
    for current in 0..4 {
        fixture.retire(current).unwrap();
        drop(fixture.open(current).unwrap());
        fixture.publish(current, true);
    }
    assert_eq!(fixture.ledger().retired_through, 2 * LENGTH);
    let retained = [fixture.private(2), fixture.private(3)];
    for restored in [0, 1] {
        fixture.retire(restored).unwrap();
        assert!(matches!(fixture.open(restored), Err(StorageError::Retired)));
        assert!(fixture.private(restored).is_empty());
    }
    // Rounds above the floor keep their original records and still open.
    assert_eq!(fixture.ledger().retired_through, 2 * LENGTH);
    drop(fixture.open(2).unwrap());
    assert_eq!([fixture.private(2), fixture.private(3)], retained);
}

#[cfg(unix)]
#[test]
fn a_refused_removal_stays_listed_and_finishes_later() {
    let fixture = Fixture::new("pq-retention-retry", 4);
    for current in 0..3 {
        drop(fixture.open(current).unwrap());
        fixture.publish(current, true);
    }
    // A backup tool holds one record through a second link. Its removal is
    // refused, while the other finished round still leaves custody.
    let slot = hex::encode(fixture.rounds[0].slot());
    let deliveries = fixture.home.open_child("deliveries").unwrap();
    let linked = deliveries.path().join(format!("deal-{slot}-00.norito"));
    let backup = fixture.home.path().with_file_name("backup");
    std::fs::hard_link(&linked, &backup).unwrap();
    assert!(fixture.retire(3).is_err());
    let ledger = fixture.ledger();
    assert_eq!(ledger.retired_through, 2 * LENGTH);
    assert_eq!(
        ledger
            .rounds
            .iter()
            .map(|entry| entry.boundary)
            .collect::<Vec<_>>(),
        [3 * LENGTH, LENGTH]
    );
    assert!(fixture.private(1).is_empty());
    assert!(matches!(fixture.open(0), Err(StorageError::Retired)));
    // The new round is unaffected, and the next attempt completes the removal.
    drop(fixture.open(3).unwrap());
    std::fs::remove_file(backup).unwrap();
    fixture.retire(3).unwrap();
    assert!(fixture.private(0).is_empty());
    assert_eq!(fixture.ledger().rounds.len(), 2);
}

#[cfg(unix)]
#[test]
fn a_linked_or_foreign_staged_file_blocks_only_its_own_round() {
    let fixture = Fixture::new("pq-retention-staged-link", 4);
    for current in 0..3 {
        drop(fixture.open(current).unwrap());
        fixture.publish(current, true);
    }
    // A backup tool links one public frame, and an operator leaves a readable note.
    let input = &fixture.inbox.input;
    let linked = beacon_name(fixture.rounds[0].boundary() - 2);
    let backup = fixture.home.path().with_file_name("backup");
    std::fs::hard_link(input.path().join(linked), &backup).unwrap();
    std::fs::write(input.path().join("notes.txt"), b"operator").unwrap();
    assert!(fixture.retire(3).is_err());
    // No secret of either round remains, and the other round's frames are gone.
    assert!(fixture.private(0).is_empty());
    assert!(fixture.private(1).is_empty());
    assert!(fixture.staged(0) > 0);
    assert_eq!(fixture.staged(1), 0);
    assert_eq!(fixture.staged(2), 5);
    let listed: Vec<_> = fixture.ledger().rounds.iter().map(|e| e.boundary).collect();
    assert_eq!(listed, [3 * LENGTH, LENGTH]);
    // The next attempt completes the removal and keeps the operator's file.
    std::fs::remove_file(backup).unwrap();
    fixture.retire(3).unwrap();
    assert_eq!(fixture.staged(0), 0);
    assert_eq!(fixture.ledger().rounds.len(), 1);
    assert!(names(input).contains(&"notes.txt".to_owned()));
}

#[test]
fn staged_frames_stay_until_both_certified_originals_are_archived() {
    let fixture = Fixture::new("pq-retention-archive", 3);
    for current in 0..2 {
        drop(fixture.open(current).unwrap());
    }
    fixture.publish(0, false);
    let boundary = fixture.rounds[0].boundary();
    fixture.inbox.retire(boundary).unwrap();
    publish_beacon(&fixture.inbox.archive, boundary - 2, b"frame").unwrap();
    fixture.inbox.retire(boundary).unwrap();
    assert_eq!(fixture.staged(0), 5);
    publish_beacon(&fixture.inbox.archive, boundary - 1, b"frame").unwrap();
    fixture.publish(1, true);
    fixture.retire(2).unwrap();
    assert_eq!(fixture.staged(0), 0);
    assert_eq!(fixture.staged(1), 5);
    assert_eq!(names(&fixture.inbox.archive).len(), 4);
}

#[test]
fn a_full_or_damaged_ledger_never_replaces_custody() {
    let fixture = Fixture::new("pq-retention-ledger", 2);
    let entry = |boundary: u64| Entry {
        boundary,
        slot: [u8::try_from(boundary).unwrap(); 48],
        seat: 0,
        seats: 4,
    };
    let round = &fixture.rounds[1];
    let mut full = Ledger {
        retired_through: 3,
        rounds: (0..MAX_ROUNDS).map(|_| entry(200)).collect(),
    };
    full.write(&fixture.home).unwrap();
    assert!(matches!(
        enroll(&fixture.home, round, 0),
        Err(StorageError::Invalid)
    ));
    // Only an already retired entry gives way to the new round.
    full.rounds[7] = entry(3);
    full.write(&fixture.home).unwrap();
    enroll(&fixture.home, round, 0).unwrap();
    let ledger = fixture.ledger();
    assert_eq!(ledger.rounds.len(), MAX_ROUNDS);
    assert_eq!(ledger.rounds.last().unwrap().slot, *round.slot());
    assert!(ledger.rounds.iter().all(|entry| entry.boundary > 3));
    // The same slot cannot change seats, and enrollment is idempotent.
    enroll(&fixture.home, round, 0).unwrap();
    assert_eq!(fixture.ledger(), ledger);
    assert!(matches!(
        enroll(&fixture.home, round, 1),
        Err(StorageError::Conflict)
    ));
    fixture
        .home
        .write_atomic(LEDGER, b"damaged", PublishMode::Replace)
        .unwrap();
    assert!(matches!(fixture.open(1), Err(StorageError::Invalid)));
    assert!(fixture.private(1).is_empty());
}

#[test]
fn a_restart_does_not_stage_a_finished_round_again() {
    let fixture = Fixture::new("pq-retention-replayed", 3);
    for current in 0..fixture.rounds.len() {
        fixture.retire(current).unwrap();
        drop(fixture.open(current).unwrap());
        fixture.publish(current, true);
    }
    assert_eq!(fixture.staged(0), 0, "the first round is retired");

    // Replay checks every decided frame again and keeps what it needs. The archive
    // already holds these originals, and the ledger no longer lists their round.
    let boundary = fixture.rounds[0].boundary();
    let control = ControlWitness::try_from_slice(&[1; 48]).unwrap();
    for height in [boundary - 2, boundary - 1] {
        fixture.inbox.retain(height, &control, b"frame").unwrap();
        let read = fixture.inbox.read(height, Some(&control), 64).unwrap();
        assert_eq!(read.as_slice(), b"frame");
    }
    assert_eq!(fixture.staged(0), 0, "nothing would remove a second copy");

    // A frame that the archive does not hold is still staged.
    fixture
        .inbox
        .retain(boundary - 2, &control, b"proposal")
        .unwrap();
    assert_eq!(fixture.staged(0), 1);
}

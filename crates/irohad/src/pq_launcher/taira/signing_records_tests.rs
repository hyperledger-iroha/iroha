//! The offline command over records that the former release wrote with test keys. Their
//! instance is `11…11`. A test names it as the global chain or as a lane.

use super::*;
use tempfile::TempDir;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../../iroha_sumeragi/src/safety/predecessor/fixtures/bls-",
            $name,
            ".record"
        ))
        .as_slice()
    };
}

const ELSEWHERE: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

/// One stopped seat: its records and a store with some lane frames.
struct Seat {
    home: TempDir,
    instance: String,
}

impl Seat {
    fn new(record: &[u8], frames: u64) -> Self {
        let home = tempfile::tempdir().unwrap();
        let instance = "11".repeat(32);
        let seat = Self { home, instance };
        fs::create_dir_all(seat.records().join(&seat.instance)).unwrap();
        seat.add(record);
        fs::write(seat.records().join("store_id"), b"id").unwrap();
        let lane = seat.store().join("lanes").join(&seat.instance);
        fs::create_dir_all(&lane).unwrap();
        for height in 1..=frames {
            fs::write(lane.join(format!("{height:020}.frame")), b"").unwrap();
        }
        fs::create_dir_all(seat.store().join("blocks/canonical")).unwrap();
        seat.end_global_store_at(frames);
        seat
    }

    /// Write one more record under its own key, or replace that key's record.
    fn add(&self, record: &[u8]) {
        let decoded = predecessor::decode(&BlsCrypto::new(), record).unwrap();
        let name = FileRecordStore::record_name(&decoded.key);
        fs::write(self.records().join(&self.instance).join(name), record).unwrap();
    }

    fn records(&self) -> PathBuf {
        self.home.path().join("sumeragi-records")
    }

    fn store(&self) -> PathBuf {
        self.home.path().join("store")
    }

    fn end_global_store_at(&self, height: u64) {
        let hashes = vec![0; usize::try_from(height).unwrap() * Hash::LENGTH];
        fs::write(self.store().join("blocks/canonical/blocks.hashes"), hashes).unwrap();
    }

    /// Every file below the seat with its content.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut open = vec![self.home.path().to_path_buf()];
        while let Some(directory) = open.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files.insert(path.clone(), Vec::new());
                    open.push(path);
                } else {
                    files.insert(path.clone(), fs::read(path).unwrap());
                }
            }
        }
        files
    }

    /// The record's instance as a lane, whose last block comes from the frames.
    fn lane<T>(&self, action: impl FnOnce(&Path, &Blocks<'_>) -> T) -> T {
        self.blocks(ELSEWHERE, 0, action)
    }

    fn blocks<T>(
        &self,
        global: &str,
        last: u64,
        action: impl FnOnce(&Path, &Blocks<'_>) -> T,
    ) -> T {
        let store = self.store();
        action(
            &self.records(),
            &Blocks {
                store: &store,
                global,
                last,
            },
        )
    }
}

fn decision(seat: &Seat) -> (String, Option<bool>) {
    seat.lane(|records, blocks| check(records, Some(blocks)).unwrap())
}

#[test]
fn the_original_networks_global_instance_is_the_live_directory_name() {
    assert_eq!(
        global_instance().unwrap(),
        "b2e4b1d5c9d1774f9b2c497508ea4b88a4fca8b40201821a5457675b928b5bc9"
    );
}

#[test]
fn a_check_prints_kinds_heights_and_views_and_writes_nothing() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    let before = seat.files();
    let (report, allowed) = decision(&seat);
    assert_eq!(allowed, Some(true));
    let mut lines = report.lines();
    let line = lines.next().unwrap();
    assert!(line.starts_with(&format!("{} ", seat.instance)));
    assert!(
        line.ends_with(" ready: last-block=4 height=5 timeout-view=36 timeout-certificate-view=35")
    );
    let rows = format!(
        r#"{{"instance":"{}","kind":"timeout","height":5,"view":36}}"#,
        seat.instance
    );
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [format!(r#"{{"records":[{rows}],"decision":"allowed"}}"#)]
    );
    // The last line is JSON, and without a store nothing is decided.
    let (report, allowed) = check(&seat.records(), None).unwrap();
    assert_eq!(allowed, None);
    let last = report.lines().last().unwrap();
    let value = norito::json::parse_value(last).unwrap();
    assert_eq!(value.get("decision").unwrap().as_str(), Some("not-decided"));
    assert_eq!(seat.files(), before);
}

#[test]
fn every_kind_of_block_in_progress_refuses_and_is_named() {
    for (record, kinds) in [
        (fixture!("proposal-unsigned"), vec!["proposal"]),
        (fixture!("proposal-signed"), vec!["proposal"]),
        (fixture!("prepare-unsigned"), vec!["prepare"]),
        (fixture!("prepare-signed"), vec!["prepare"]),
        (fixture!("prepare-and-lock"), vec!["prepare", "lock"]),
        (fixture!("lock-only"), vec!["lock"]),
        (
            fixture!("timeout-with-prepare-qc"),
            vec!["prepare-certificate", "timeout"],
        ),
        (
            fixture!("timeout-certificate-with-prepare-qc"),
            vec!["prepare-certificate", "timeout"],
        ),
    ] {
        let seat = Seat::new(record, 4);
        let before = seat.files();
        let (report, allowed) = decision(&seat);
        assert_eq!(allowed, Some(false), "{report}");
        assert!(report.contains("REFUSED: last-block=4 a block may be in progress"));
        for kind in kinds {
            assert!(report.contains(&format!(r#""kind":"{kind}""#)), "{report}");
        }
        assert!(seat.lane(take_over).is_err());
        assert_eq!(seat.files(), before);
        // The same record is evidence once that block is in the store.
        let seat = Seat::new(record, 5);
        assert_eq!(decision(&seat).1, Some(true));
    }
}

/// The rule is the same for the global chain and for a lane, and one refusal counts for all.
#[test]
fn one_refused_record_hands_nothing_over() {
    for record in [
        fixture!("proposal-signed"),
        fixture!("prepare-signed"),
        fixture!("lock-only"),
    ] {
        let seat = Seat::new(record, 4);
        for other in [
            fixture!("idle-first-seat-1"),
            fixture!("idle-first-seat-2"),
            fixture!("idle-first-seat-3"),
        ] {
            seat.add(other);
        }
        let before = seat.files();
        for global in [ELSEWHERE, seat.instance.as_str()] {
            seat.blocks(global, 4, |records, blocks| {
                let (report, allowed) = check(records, Some(blocks)).unwrap();
                assert_eq!(allowed, Some(false));
                assert_eq!(report.matches(" ready: ").count(), 3, "{report}");
                assert_eq!(report.matches(" REFUSED: ").count(), 1, "{report}");
                assert!(take_over(records, blocks).is_err());
            });
            assert_eq!(seat.files(), before);
        }
        // With a timeout in its place all four are handed over.
        seat.add(fixture!("idle-next"));
        assert_eq!(seat.lane(take_over).unwrap(), 4);
    }
}

#[test]
fn a_seat_that_signed_nothing_at_the_next_height_is_named_too() {
    let seat = Seat::new(fixture!("fresh-next"), 4);
    let (report, allowed) = decision(&seat);
    assert_eq!(allowed, Some(true));
    assert!(report.contains(r#""kind":"nothing","height":5,"view":null"#));
}

#[test]
fn the_last_block_comes_from_the_right_place() {
    // A lane without the parent of the record's height lost blocks.
    let seat = Seat::new(fixture!("idle-next"), 3);
    let (report, allowed) = decision(&seat);
    assert_eq!(allowed, Some(false));
    assert!(report.contains("above the next height"), "{report}");
    // The global chain uses the given last block and ignores lane frames.
    let instance = seat.instance.clone();
    let global = |last| {
        seat.end_global_store_at(last);
        seat.blocks(&instance, last, |records, blocks| {
            check(records, Some(blocks)).unwrap().1
        })
    };
    assert_eq!(
        (global(3), global(4), global(5)),
        (Some(false), Some(true), Some(true))
    );
    // A gap or a missing lane store decides nothing in the seat's favour.
    let frames = seat.store().join("lanes").join(&seat.instance);
    fs::remove_file(frames.join(format!("{:020}.frame", 2))).unwrap();
    let (report, allowed) = decision(&seat);
    assert_eq!(allowed, Some(false));
    assert!(report.contains("gap"), "{report}");
    fs::remove_dir_all(frames).unwrap();
    assert_eq!(decision(&seat).1, Some(false));
}

#[test]
fn unknown_or_damaged_entries_refuse() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    let directory = seat.records().join(&seat.instance);
    let record = fs::read_dir(&directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    // An interrupted write of the former release.
    let staged = record.with_extension("record.tmp");
    fs::write(&staged, b"half").unwrap();
    assert!(seat.lane(|records, blocks| check(records, Some(blocks)).is_err()));
    fs::remove_file(staged).unwrap();
    // Another key's name, and damaged bytes, are named and refuse.
    let renamed = directory.join(format!("{}.record", "ab".repeat(32)));
    fs::rename(&record, &renamed).unwrap();
    let (report, allowed) = decision(&seat);
    assert_eq!(allowed, Some(false));
    assert!(report.contains("abababab REFUSED"), "{report}");
    fs::rename(&renamed, &record).unwrap();
    let mut bytes = fs::read(&record).unwrap();
    bytes[40] ^= 1;
    fs::write(&record, bytes).unwrap();
    assert_eq!(decision(&seat).1, Some(false));
    fs::remove_file(&record).unwrap();
    assert!(seat.lane(|records, blocks| check(records, Some(blocks)).is_err()));
}

/// The key of the fixtures' first seat.
fn first_key() -> PublicKey {
    let record = fixture!("idle-next");
    let key = predecessor::decode(&BlsCrypto::new(), record).unwrap().key;
    PublicKey::from_bytes(Algorithm::BlsNormal, key.as_bytes()).unwrap()
}

/// The start guard as the global chain's validator with the fixtures' first key.
fn start(seat: &Seat, global: &str, fresh: bool, restored: bool) -> Result<(), String> {
    guard(&seat.records(), &first_key(), global, fresh, restored).map_err(|error| error.to_string())
}

/// The complete command, as an operator types it. The records are those of a lane.
fn typed(seat: &Seat, action: &[&str]) -> Result<(), String> {
    let (store, records) = (seat.store(), seat.records());
    let mut line = vec!["signing-records"];
    line.extend(action);
    line.extend(["--store", store.to_str().unwrap(), "--last-block", "4"]);
    line.push(records.to_str().unwrap());
    run(Request::try_parse_from(line).unwrap()).map_err(|error| error.to_string())
}

/// Both commands that write the records refuse while another program uses them or the store. The
/// other program is `taira-cut-run vote` or a node. Without the locks the first call succeeds.
#[test]
fn a_seat_in_use_is_neither_handed_over_nor_returned() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    let lock = seat.store().join(".kura.lock");
    fs::write(&lock, b"").unwrap();
    let refuse_all = |actions: &[&[&str]]| {
        let before = seat.files();
        for (path, reason) in [
            (seat.records(), "uses the signing records"),
            (lock.clone(), "uses the store"),
        ] {
            let user = File::open(path).unwrap();
            user.try_lock().unwrap();
            for action in actions {
                let error = typed(&seat, action).unwrap_err();
                assert!(error.contains(reason), "{action:?}: {error}");
                assert!(error.contains("Nothing was changed"), "{error}");
            }
        }
        assert_eq!(seat.files(), before);
    };
    refuse_all(&[&["take-over"]]);
    // The other program has ended, and the command keeps no lock behind it.
    typed(&seat, &["take-over"]).unwrap();
    load(&seat);
    refuse_all(&[&["give-back"], &["give-back", "--replace"]]);
    typed(&seat, &["give-back"]).unwrap();
    typed(&seat, &["give-back", "--replace"]).unwrap();
}

/// The node keeps the records locked as long as it runs, and it does not start beside another
/// program that has them.
#[test]
fn a_start_locks_the_records_until_the_process_ends() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    let (key, global) = (first_key(), seat.instance.clone());
    seat.lane(take_over).unwrap();
    let admit = || admit(&seat.records(), &key, &global, false, false);
    let node = admit().unwrap().expect("a lock on the records");
    let error = admit().unwrap_err().to_string();
    assert!(error.contains("uses the signing records"), "{error}");
    let error = typed(&seat, &["give-back", "--replace"]).unwrap_err();
    assert!(error.contains("uses the signing records"), "{error}");
    drop(node);
    // A start that is refused for another reason keeps no lock.
    let fresh = super::admit(&seat.records(), &key, &global, true, false);
    assert!(fresh.is_err());
    drop(admit().unwrap());
    // Without records there is nothing to lock, and nothing is made.
    fs::remove_dir_all(seat.records()).unwrap();
    assert!(admit().unwrap().is_none());
    assert!(!seat.records().exists());
}

#[test]
fn a_start_needs_the_hand_over_and_never_goes_around_the_records() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    let global = seat.instance.clone();
    let refused = |result: Result<(), String>, reason: &str| {
        let error = result.unwrap_err();
        assert!(error.contains(reason), "{error}");
    };
    refused(start(&seat, &global, true, false), "assert-fresh-key");
    refused(start(&seat, &global, false, false), "not handed over");
    refused(start(&seat, &global, false, true), "not handed over");
    assert_eq!(seat.lane(take_over).unwrap(), 1);
    start(&seat, &global, false, false).unwrap();
    refused(start(&seat, &global, true, false), "assert-fresh-key");
    refused(start(&seat, &global, false, true), "storage-restored");
    // A seat without any record, such as a rehearsal copy, is not concerned.
    fs::remove_dir_all(seat.records()).unwrap();
    start(&seat, &global, false, false).unwrap();
    assert!(!seat.records().exists());
}

/// A node of the new release loads the record. From then on it may have signed.
fn load(seat: &Seat) -> PathBuf {
    use iroha_core::sumeragi::driver::traits::RecordStore as _;
    let store = open(&seat.records()).unwrap();
    let record = predecessor::decode(&BlsCrypto::new(), fixture!("idle-next")).unwrap();
    store.load(&record.instance, &record.key).unwrap();
    store.record_path(&record.instance, &record.key)
}

fn give(seat: &Seat, replace: bool) -> io::Result<String> {
    seat.lane(|records, blocks| give_back(records, blocks, replace))
}

#[test]
fn a_rollback_raises_only_what_the_new_release_loaded() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    assert!(give(&seat, true).is_err(), "nothing was handed over");
    seat.lane(take_over).unwrap();
    let report = give(&seat, false).unwrap();
    assert!(
        report.contains("keep, unused: last-block=4 height=5 timeout-view=37"),
        "{report}"
    );

    let path = load(&seat);
    let before = seat.files();
    let report = give(&seat, false).unwrap();
    assert!(
        report.contains("raise above: last-block=4 height=5 timeout-view=37"),
        "{report}"
    );
    assert_eq!(seat.files(), before, "deciding changes nothing");
    give(&seat, true).unwrap();
    let (raised, _) = read(&seat.instance, &path).unwrap();
    assert_eq!(Held::of(&raised).timeout, Some(38));
    assert!(!path.with_extension("record.tmp").exists());
    // The seat's records are in the known layout again, for this and for a later cut.
    let (report, allowed) = decision(&seat);
    assert_eq!(allowed, Some(true), "{report}");
    give(&seat, true).unwrap();
    seat.lane(take_over).unwrap();
}

#[test]
fn a_block_after_the_hand_over_ends_the_way_back() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    seat.lane(take_over).unwrap();
    load(&seat);
    let lane = seat.store().join("lanes").join(&seat.instance);
    fs::write(lane.join(format!("{:020}.frame", 5)), b"").unwrap();
    let before = seat.files();
    for replace in [false, true] {
        let error = give(&seat, replace).unwrap_err().to_string();
        assert!(error.contains("last block"), "{error}");
    }
    assert_eq!(seat.files(), before);
}

#[test]
fn the_global_store_must_end_at_the_given_block() {
    let seat = Seat::new(fixture!("idle-next"), 4);
    let take = |last| {
        seat.blocks(&seat.instance, last, |records, blocks| {
            take_over(records, blocks)
        })
    };
    // Blocks 5 and 6 exist: another run used this key after the former release stopped.
    seat.end_global_store_at(6);
    let before = seat.files();
    for last in [0, 3, 4, 5, u64::MAX] {
        assert!(take(last).is_err());
        let (report, allowed) = seat.blocks(&seat.instance, last, |records, blocks| {
            check(records, Some(blocks)).unwrap()
        });
        assert_eq!(allowed, Some(false), "{report}");
        assert!(report.contains("does not end"), "{report}");
    }
    assert_eq!(seat.files(), before);
    seat.end_global_store_at(4);
    assert_eq!(take(4).unwrap(), 1);
    // After a later block the way back is closed, whatever number is given.
    load(&seat);
    seat.end_global_store_at(5);
    for last in [4, 5] {
        let refused = seat.blocks(&seat.instance, last, |records, blocks| {
            give_back(records, blocks, false)
        });
        assert!(refused.is_err());
    }
}

//! The walk over certified lane States, the folder check and the State text reader.

use super::*;
use crate::sumeragi::lanes::tests::record;
use iroha_data_model::sumeragi_lanes::{
    SumeragiLaneCustody, SumeragiLaneCustodySigners, SumeragiLaneMerge,
};

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"lane table")))
}

/// A lane State that holds `record` and nothing else.
fn active(record: &SumeragiLaneRecord) -> SumeragiLaneState {
    SumeragiLaneState {
        lanes: vec![record.clone()],
        incarnations: 1,
        ..SumeragiLaneState::default()
    }
}

/// A new lane record whose merge cursor is its genesis.
fn created() -> SumeragiLaneRecord {
    let mut record = record(None);
    record.merged = genesis(&network(), &record);
    record
}

fn frontier(height: u64) -> SumeragiLaneFrontier {
    SumeragiLaneFrontier {
        height,
        block_hash: [4; 32],
        result: [5; 32],
    }
}

fn merge(record: &SumeragiLaneRecord, from: u64, to: u64) -> SumeragiLaneMergeSection {
    SumeragiLaneMergeSection {
        merges: vec![SumeragiLaneMerge {
            lane: record.lane,
            incarnation: record.incarnation,
            from,
            to,
            tip_hash: [4; 32],
            tip_result: [5; 32],
        }],
        ..SumeragiLaneMergeSection::default()
    }
}

/// The custody row of an open lane, with the record's own cursor.
fn custody(record: &SumeragiLaneRecord) -> SumeragiLaneCustody {
    SumeragiLaneCustody {
        lane: record.lane,
        incarnation: record.incarnation,
        instance: [6; 32],
        created_at: record.created_at,
        merged: record.merged,
        signer_count: 4,
        signers: SumeragiLaneCustodySigners::default(),
        evidence_horizon: 1,
        slashing_delay: 1,
        retired_at: None,
    }
}

/// A walk that has seen `record` at global height 5.
fn walked(record: &SumeragiLaneRecord) -> Walk {
    let mut walk = Walk::new(network());
    walk.observe(5, active(record), None).unwrap();
    walk
}

#[test]
fn a_walk_follows_every_merge_and_remembers_a_forgotten_incarnation() {
    let mut record = created();
    let mut walk = walked(&record);
    record.merged = frontier(3);
    walk.observe(6, active(&record), Some(&merge(&record, 1, 3)))
        .unwrap();
    // The lane retires: only its custody row is left, and later not even that.
    let retired = SumeragiLaneState {
        custody: vec![SumeragiLaneCustody {
            lane: record.lane,
            incarnation: record.incarnation,
            merged: record.merged,
            retired_at: Some(9),
            ..custody(&record)
        }],
        incarnations: 1,
        ..SumeragiLaneState::default()
    };
    walk.observe(9, retired, None).unwrap();
    let forgotten = SumeragiLaneState {
        incarnations: 1,
        ..SumeragiLaneState::default()
    };
    walk.observe(10, forgotten.clone(), None).unwrap();
    let known = &walk.lanes[&(record.lane, record.incarnation)];
    assert_eq!(known.frontier, frontier(3));
    assert_eq!((known.retired_at, known.last_merge), (Some(9), 6));
    assert_eq!(walk.last, forgotten);
}

#[test]
fn a_walk_refuses_a_merge_that_does_not_continue_the_lane() {
    let record = created();
    let mut other = record.clone();
    other.incarnation = [8; 32];
    for (section, reason) in [
        (merge(&record, 2, 3), "merges blocks 2 to 3 after block 0"),
        (merge(&record, 1, 0), "merges blocks 1 to 0 after block 0"),
        (merge(&other, 1, 3), "merges an unknown incarnation"),
    ] {
        let mut moved = record.clone();
        moved.merged = frontier(3);
        let error = walked(&record)
            .observe(6, active(&moved), Some(&section))
            .unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn a_walk_refuses_a_cursor_a_record_or_a_custody_row_without_a_cause() {
    let record = created();
    let mut moved = record.clone();
    moved.merged = frontier(3);
    let mut pinned = record.clone();
    pinned.created_at += 1;
    let row = |merged, retired_at| SumeragiLaneCustody {
        merged,
        retired_at,
        ..custody(&record)
    };
    let with = |row: SumeragiLaneCustody| SumeragiLaneState {
        custody: vec![row],
        ..active(&record)
    };
    let mut unknown = row(record.merged, None);
    unknown.incarnation = [8; 32];
    for (state, reason) in [
        (active(&moved), "moved its merge cursor without a merge"),
        (active(&pinned), "changed its pinned record"),
        (with(unknown), "keeps an unknown incarnation"),
        (
            with(row(frontier(3), None)),
            "custody names another merge cursor",
        ),
    ] {
        let error = walked(&record).observe(6, state, None).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    // A retirement height is written once.
    let mut walk = walked(&record);
    walk.observe(6, with(row(record.merged, Some(6))), None)
        .unwrap();
    for changed in [Some(7), None] {
        let error = walk
            .observe(7, with(row(record.merged, changed)), None)
            .unwrap_err();
        assert!(error.contains("changed its retirement height"), "{error}");
    }
}

#[test]
fn a_state_that_differs_from_the_walk_gives_no_rows() {
    let folder = tempfile::tempdir().unwrap();
    let record = created();
    let walk = walked(&record);
    let text = |lanes: &SumeragiLaneState| {
        format!(
            r#"{{"world":{{"sumeragi_lanes":{{"blocks":{},"revert":null}}}}}}"#,
            json::to_json(lanes).unwrap()
        )
    };
    let mut other = active(&record);
    other.last_transition = 1;
    let error = walk.rows(&text(&other), folder.path()).unwrap_err();
    assert!(error.contains("names other lanes"), "{error}");
    // The State counts one more incarnation than the walk has met.
    let mut state = active(&record);
    state.incarnations = 2;
    let mut walk = Walk::new(network());
    walk.observe(5, state.clone(), None).unwrap();
    let error = walk.rows(&text(&state), folder.path()).unwrap_err();
    assert!(error.contains("the State counts 2"), "{error}");
}

#[test]
fn a_lane_without_blocks_is_described_and_a_foreign_folder_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let record = created();
    let walk = walked(&record);
    let text = format!(
        r#"{{"world":{{"sumeragi_lanes":{{"blocks":{}}}}}}}"#,
        json::to_json(&active(&record)).unwrap()
    );
    let rows = walk.rows(&text, folder.path()).unwrap();
    let [row] = rows.as_slice() else {
        panic!("one lane gives one row");
    };
    let tip = (0, record.merged.block_hash, record.merged.result);
    assert_eq!((row.frames, row.tip, row.cursor), (0, tip, Some(tip)));
    assert_eq!(row.epoch.context.0, record.merged.result);
    assert!(row.unexecuted.is_empty());
    std::fs::create_dir(folder.path().join("ab".repeat(32))).unwrap();
    let error = walk.rows(&text, folder.path()).unwrap_err();
    assert!(error.contains("no store of an original lane"), "{error}");
}

#[test]
fn a_store_holds_exactly_the_frames_up_to_the_cursor() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("lane");
    require_exact_heights(&folder, 0).unwrap();
    assert!(require_exact_heights(&folder, 1).is_err());
    std::fs::create_dir(&folder).unwrap();
    for name in [".custody.lock", ".tmp", "unfinished.tmp"] {
        std::fs::write(folder.join(name), b"").unwrap();
    }
    for height in 1..=3 {
        std::fs::write(folder.join(frame_name(height)), b"").unwrap();
    }
    require_exact_heights(&folder, 3).unwrap();
    let refused = |tip| require_exact_heights(&folder, tip).unwrap_err();
    for name in ["other.TMP", "mixed.Tmp", "unfinished.tmp.extra"] {
        std::fs::write(folder.join(name), b"").unwrap();
        assert_eq!(refused(3), format!("{name} is no lane block"));
        std::fs::remove_file(folder.join(name)).unwrap();
    }
    assert!(refused(2).contains("block 3 lies above the merge cursor 2"));
    assert!(refused(4).contains("block 4 is missing"));
    std::fs::remove_file(folder.join(frame_name(2))).unwrap();
    assert!(refused(3).contains("block 2 is missing"));
    std::fs::write(folder.join("2.frame"), b"").unwrap();
    assert!(refused(3).contains("2.frame is no lane block"));
}

#[test]
fn a_state_member_is_read_only_when_it_occurs_once() {
    assert_eq!(
        member(r#"{"a":[1, 2],"b":{"a":3}}"#, "a").unwrap(),
        "[1, 2]"
    );
    for text in [r#"{"b":{"a":3}}"#, r#"{"a":1,"a":1}"#] {
        let error = member(text, "a").unwrap_err();
        assert!(error.contains("exactly one member a"), "{error}");
    }
    assert!(member("[1]", "a").is_err());
}

/// The complete read of one captured seat. Inputs, all from the environment:
/// - `TAIRA_REAL_ARCHIVE`: original finality proofs, one `<height>.norito` for each height,
/// - `TAIRA_REAL_CONTEXTS` and `TAIRA_REAL_LANES`: as in `lanes::real_archive_tests`,
/// - `TAIRA_REAL_SNAPSHOT`: the complete State text at `TAIRA_REAL_HEIGHT`.
///
/// Prints every row, so that it can be compared with the independent readers of the capture.
#[test]
#[ignore = "needs a captured archive, contexts, lane stores and a State text"]
fn the_original_archive_describes_every_lane_incarnation() {
    let input = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let height = input("TAIRA_REAL_HEIGHT").parse().unwrap();
    let archive = input("TAIRA_REAL_ARCHIVE");
    let contexts = input("TAIRA_REAL_CONTEXTS");
    let stores = input("TAIRA_REAL_LANES");
    let started = std::time::Instant::now();
    let (walk, last) = Walk::over(Path::new(&archive), Path::new(&contexts), height).unwrap();
    assert_eq!(last.height(), height);
    eprintln!("walked to {height} in {:?}", started.elapsed());
    let state = std::fs::read_to_string(input("TAIRA_REAL_SNAPSHOT")).unwrap();
    let rows = walk.rows(&state, Path::new(&stores)).unwrap();
    eprintln!("checked in {:?}", started.elapsed());
    for row in &rows {
        eprintln!(
            "lane {} data space {} instance {} frames {} tip {} result {} cursor {:?} last merge {} \
             retired {:?} unexecuted {}",
            row.lane,
            row.dataspace,
            hex::encode(row.instance),
            row.frames,
            hex::encode(row.tip.1),
            hex::encode(row.tip.2),
            row.cursor.map(|cursor| cursor.0),
            row.last_merge,
            row.retired_at,
            row.unexecuted.len(),
        );
    }
    assert_eq!(rows.len() as u64, walk.last.incarnations);
}

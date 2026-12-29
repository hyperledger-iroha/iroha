use super::{super::publish, *};

/// Three synthetic rows: a lane with a tip and unexecuted transactions, its newer empty
/// incarnation, and a second lane without blocks.
pub(in super::super) fn example() -> Vec<Lane> {
    let row = |lane: u32, incarnation: u8, height: u64, count: u64| {
        let point = LanePoint {
            height,
            block: [31; 32],
            result: [32; 32],
        };
        Lane {
            lane,
            dataspace: u64::from(lane) + 100,
            incarnation: [incarnation; 32],
            instance: [34; 32],
            committee: [35; 32],
            epoch: LaneEpoch {
                epoch: 0,
                context: [36; 32],
            },
            state: LaneState::Active,
            frames: height,
            tip: point.clone(),
            cursor: Some(point),
            last_merge: 0,
            unexecuted: Unexecuted {
                count,
                sha256: if count == 0 {
                    Sha256::digest([]).into()
                } else {
                    [37; 32]
                },
            },
        }
    };
    let mut rows = vec![row(5, 33, 9, 4), row(5, 34, 0, 0), row(6, 33, 0, 0)];
    rows[0].state = LaneState::Retired(5900);
    rows
}

/// One more unexecuted transaction in the first row.
pub(in super::super) fn change(rows: &mut [Lane]) {
    rows[0].unexecuted.count += 1;
}

fn at(rows: &mut [Lane]) -> &mut LanePoint {
    rows[0].cursor.as_mut().unwrap()
}

#[test]
fn every_defect_of_a_table_is_refused() {
    let good = example();
    let bytes = encode(&good, 6001).unwrap();
    assert_eq!(release::decode::<Vec<Lane>>(&bytes).unwrap(), good);
    let refused = |change: &dyn Fn(&mut Vec<Lane>), reason: &str| {
        let mut rows = example();
        change(&mut rows);
        let error = encode(&rows, 6001).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    };
    refused(&Vec::clear, "not bound yet");
    refused(&|rows| rows.swap(0, 1), "not sorted");
    refused(&|rows| rows.swap(1, 2), "not sorted");
    refused(&|rows| rows[1] = rows[0].clone(), "not sorted");
    refused(&|rows| rows[0].instance = [0; 32], "identity is missing");
    refused(&|rows| rows[0].committee = [0; 32], "identity is missing");
    refused(
        &|rows| rows[0].epoch.context = [0; 32],
        "identity is missing",
    );
    refused(&|rows| at(rows).height -= 1, "does not stand");
    refused(&|rows| at(rows).block = [1; 32], "does not stand");
    refused(&|rows| at(rows).result = [1; 32], "does not stand");
    // The State may have forgotten a retired lane, but never an active one.
    let mut forgotten = example();
    forgotten[0].cursor = None;
    encode(&forgotten, 6001).unwrap();
    assert!(lines(&forgotten).join("\n").contains("already forgotten"));
    refused(&|rows| rows[1].cursor = None, "does not stand");
    refused(&|rows| rows[0].frames = 0, "number of frames");
    refused(&|rows| rows[0].frames = 8, "number of frames");
    refused(&|rows| rows[1].frames = 1, "number of frames");
    refused(
        &|rows| rows[0].last_merge = 6002,
        "after the last old block",
    );
    let late = LaneState::Retired(6002);
    refused(&|rows| rows[0].state = late.clone(), "after the last");
    refused(&|rows| rows[0].unexecuted.count = 0, "disagree");
    refused(&|rows| rows[1].unexecuted.count = 1, "disagree");
    assert!(release::decode::<Vec<Lane>>(&[&bytes[..], &[0]].concat()).is_err());
}

#[test]
fn both_derived_tables_must_be_equal() {
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let root = tmp.path().canonicalize().unwrap();
    let put = |folder: &str, files: &[(&str, &[u8])]| {
        publish(&root.join(folder), files).unwrap();
        read_both(&root.join(folder), 6001)
    };
    let bytes = encode(&example(), 6001).unwrap();
    let mut other = example();
    change(&mut other);
    let other = encode(&other, 6001).unwrap();
    let equal = put("equal", &[(TABLE, &bytes), (AGAIN, &bytes)]);
    assert_eq!(equal.unwrap(), example());
    assert!(put("different", &[(TABLE, &bytes), (AGAIN, &other)]).is_err());
    assert!(put("single", &[(TABLE, &bytes)]).is_err());
}

#[test]
fn each_incarnation_is_said_in_plain_words() {
    let text = lines(&example()).join("\n");
    for part in [
        "Lanes that continue after A: 3\n  Lane 5, data space 105, retired at block 5900\n",
        "4 CERTIFIED TRANSACTIONS WERE NEVER EXECUTED, digest 2525",
        "  Lane 5, data space 105, active\n    incarnation      2222",
        "  Lane 6, data space 106, active\n",
        "    no lane blocks\n    stored frames    0\n",
        "every certified transaction was executed",
    ] {
        assert!(text.contains(part), "{part}");
    }
}

#[test]
fn the_rows_of_the_lane_reader_become_a_sorted_table() {
    let row = |lane: u32, incarnation: u8, height: u64, retired_at| OriginalLaneRow {
        lane: iroha_model_base::topology::LaneId::new(lane),
        dataspace: iroha_model_base::topology::DataSpaceId::new(105),
        incarnation: [incarnation; 32],
        instance: [34; 32],
        committee: [35; 32],
        epoch: iroha_sumeragi::types::EpochId {
            epoch: 0,
            context: iroha_sumeragi::types::Hash32([36; 32]),
        },
        retired_at,
        frames: height,
        tip: (height, [31; 32], [32; 32]),
        cursor: Some((height, [31; 32], [32; 32])),
        last_merge: 40,
        unexecuted: [[2; 32], [1; 32]].into(),
    };
    let rows = table(vec![
        row(6, 33, 2, Some(50)),
        row(5, 34, 0, None),
        row(5, 33, 9, None),
    ]);
    encode(&rows, 60).unwrap();
    let order: Vec<_> = rows.iter().map(|r| (r.lane, r.incarnation[0])).collect();
    assert_eq!(order, [(5, 33), (5, 34), (6, 33)]);
    assert_eq!(rows[2].state, LaneState::Retired(50));
    assert_eq!(rows[0].tip, rows[0].cursor.clone().unwrap());
    let digest = Sha256::digest([[1; 32], [2; 32]].concat());
    assert_eq!(rows[0].unexecuted.count, 2);
    assert_eq!(rows[0].unexecuted.sha256, <[u8; 32]>::from(digest));
    // A repeated incarnation is refused, not merged.
    let twice = table(vec![row(5, 33, 9, None), row(5, 33, 9, None)]);
    assert!(encode(&twice, 60).is_err());
}

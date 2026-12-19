//! Replay Lean's q77 round-ten decoder and native AMX deadline examples in Rust.

use std::convert::Infallible;

use fastpq_isi::compact_challenge::{RawTapeErrorV1, RawTapeMessageV1, RawTapeRoundV1, RawTapeV1};
use iroha_data_model::sumeragi_amx::{
    AmxBeginV1, AmxDecidedV1, AmxGlobalEntryV1, AmxOutcomeV1, AmxYesV1, SumeragiAmxState,
};
use iroha_model_base::topology::DataSpaceId;
use norito::derive::JsonDeserialize;

#[derive(JsonDeserialize)]
struct Vectors {
    samplers: Vec<Tape>,
    closures: Vec<Close>,
}

#[derive(JsonDeserialize)]
struct Tape {
    words: Vec<u64>,
    positions: Option<Vec<u32>>,
}

#[derive(JsonDeserialize)]
struct Close {
    deadline: u64,
    expiry: u64,
    height: u64,
    time: u64,
    prior_commit: Option<bool>,
    written_commits: Vec<bool>,
    retained: bool,
}

fn vectors() -> Vectors {
    norito::json::from_str(include_str!("../../../formal/lean/vectors/fastpq_amx.json"))
        .expect("valid Lean vectors")
}

#[test]
fn fastpq_query_positions_match_lean() {
    let round = RawTapeRoundV1::new(10).unwrap();
    for tape in vectors().samplers {
        let bytes: Vec<_> = tape.words.iter().flat_map(|n| n.to_le_bytes()).collect();
        let decoded = RawTapeV1::from_bytes(round, &bytes).and_then(|raw| raw.decode());
        match (decoded, tape.positions) {
            (Ok(RawTapeMessageV1::Queries(actual)), Some(expected)) => assert_eq!(actual, expected),
            (Err(RawTapeErrorV1::Length | RawTapeErrorV1::Exhausted), None) => {}
            mismatch => panic!("unexpected query result {mismatch:?}"),
        }
    }
}

#[test]
fn amx_block_close_matches_lean() {
    let tx = [3; 32];
    for case in vectors().closures {
        let entry = AmxGlobalEntryV1 {
            begin: AmxBeginV1 {
                tx,
                participants: vec![DataSpaceId::new(1), DataSpaceId::new(2)],
                deadline: case.deadline,
                expires_at_ms: case.expiry,
            },
            begun_at: 10,
            begun_time_ms: 100,
            original_cadence_ms: 1000,
            yes: if case.prior_commit == Some(true) {
                [1_u8, 2]
                    .map(|i| AmxYesV1 {
                        participant: DataSpaceId::new(u64::from(i)),
                        effects_hash: [11 * i; 32],
                    })
                    .to_vec()
            } else {
                Vec::new()
            },
            decided: case.prior_commit.map(|commit| AmxDecidedV1 {
                outcome: if commit {
                    AmxOutcomeV1::Commit
                } else {
                    AmxOutcomeV1::Abort
                },
                height: 11,
                time_ms: 101,
            }),
        };
        let mut state = SumeragiAmxState {
            transactions: vec![entry.clone()],
            ..SumeragiAmxState::default()
        };
        let mut commits = Vec::new();
        let count = state
            .expire(case.height, case.time, |d| {
                assert_eq!(d.tx, tx);
                commits.push(d.outcome == AmxOutcomeV1::Commit);
                Ok::<(), Infallible>(())
            })
            .unwrap();
        assert_eq!(count, commits.len());
        assert_eq!(commits, case.written_commits);
        assert_eq!(
            state.transactions,
            if case.retained { vec![entry] } else { vec![] }
        );
        assert_eq!(
            state
                .expire(case.height, case.time, |_| Ok::<(), Infallible>(()))
                .unwrap(),
            0
        );
    }
}

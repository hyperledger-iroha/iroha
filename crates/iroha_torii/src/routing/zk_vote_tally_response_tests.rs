use super::*;
fn election(options: u32, tally: Vec<u64>) -> iroha_core::state::ElectionState {
    iroha_core::state::ElectionState {
        options,
        tally,
        ..iroha_core::state::ElectionState::default()
    }
}
#[test]
fn tally_response_rejects_corrupt_or_oversized_election_state() {
    for (options, tally) in [
        (0, Vec::new()),
        (64, Vec::new()),
        (64, vec![0; 65]),
        (65, vec![0; 65]),
    ] {
        let state = election(options, tally);
        assert!(validated_zk_vote_tally_response("corrupt", Some(&state)).is_err());
    }
}
#[test]
fn tally_response_accepts_v1_boundaries_and_missing_elections() {
    for (options, tally_len) in [(1, 1), (64, 64)] {
        let state = election(options, vec![7; tally_len]);
        let response = validated_zk_vote_tally_response("bounded", Some(&state)).unwrap();
        assert_eq!(response.tally.len(), tally_len);
    }
    let missing = validated_zk_vote_tally_response("missing", None).unwrap();
    assert!(!missing.finalized);
    assert!(missing.tally.is_empty());
}

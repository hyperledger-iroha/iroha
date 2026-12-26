use super::*;

fn proof(height: u64) -> SumeragiFinalityProof {
    let bytes: &[u8] = match height {
        1 => include_bytes!("../../../../fixtures/sumeragi/taira-adoption/1.norito"),
        2 => include_bytes!("../../../../fixtures/sumeragi/taira-adoption/2.norito"),
        3 => include_bytes!("../../../../fixtures/sumeragi/taira-adoption/3.norito"),
        _ => unreachable!(),
    };
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

fn source() -> (TransitionConsensus, TairaSourceAnchorV1) {
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let mut progress = Progress::begin(&origin).unwrap();
    let mut history = origin.into_history();
    let second = history.advance_with_source_anchor(&proof(2)).unwrap();
    progress.advance(&second).unwrap();
    let cut = progress.finish(history.clone(), &second).unwrap();
    let third = history.advance_with_source_anchor(&proof(3)).unwrap();
    (cut, third)
}

#[test]
fn next_authority_is_the_exact_already_scheduled_native_context() {
    let (cut, third) = source();
    assert_eq!(cut.schedule().tip(), Some(2));
    assert_eq!(cut.next().unwrap().height, 3);
    let bytes = cut.projection_bytes().unwrap();
    let projection: TairaNposProjectionV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(projection.schedule, *cut.schedule());
    assert_eq!(projection.obligations, cut.obligations().unwrap());
    assert_eq!(projection.tip, cut.history.tip());
    assert_eq!(projection.pulses, *cut.pulses());
    assert_eq!(projection.preparations, *cut.preparations());
    assert_eq!(
        cut.next().unwrap().epoch,
        third.commitment().schedule.current
    );
    let next = cut
        .candidate_schedule(&third.commitment().schedule)
        .unwrap();
    assert_eq!(next.tip(), Some(3));
    let obligations = cut.obligations().unwrap();
    assert_eq!(obligations.live.len(), 4);
    for seat in third.committee() {
        let key = seat.validator.public_key();
        assert_eq!(
            obligations.live[key],
            third
                .commitment()
                .schedule
                .current
                .authorization
                .last_height
        );
        assert!(obligations.historical[key] >= obligations.live[key]);
    }
    cut.verify_projection(cut.schedule(), cut.pulses(), &BTreeMap::new())
        .unwrap();
    assert_eq!(
        cut.verify_projection(&next, cut.pulses(), &BTreeMap::new()),
        Err(TransitionError::Schedule)
    );
}

#[test]
fn replayed_substituted_or_foreign_candidate_cannot_rewrite_authority() {
    let (cut, third) = source();
    let candidate = third.commitment().schedule.clone();
    let mut bad = candidate.clone();
    bad.current.committee.swap(0, 1);
    assert!(cut.candidate_schedule(&bad).is_err());
    bad = candidate.clone();
    bad.current.mode = ConsensusMode::Permissioned;
    assert!(cut.candidate_schedule(&bad).is_err());
    bad = candidate.clone();
    bad.height += 1;
    assert!(cut.candidate_schedule(&bad).is_err());
    bad = candidate.clone();
    bad.current.leader_seed[0] ^= 1;
    assert!(cut.candidate_schedule(&bad).is_err());
    assert!(cut.verify_successors(&proof(2), &proof(3)).is_err());
    assert!(cut.verify_successors(&proof(3), &proof(3)).is_err());
    assert_eq!(cut.schedule().tip(), Some(2));
    assert!(cut.candidate_schedule(&candidate).is_ok());
}

#[test]
fn wrong_cut_or_duplicate_edge_is_refused() {
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let mut progress = Progress::begin(&origin).unwrap();
    let mut history = origin.into_history();
    let second = history.advance_with_source_anchor(&proof(2)).unwrap();
    progress.advance(&second).unwrap();
    assert_eq!(progress.advance(&second), Err(TransitionError::Schedule));
    let third = history.advance_with_source_anchor(&proof(3)).unwrap();
    assert!(progress.finish(history, &third).is_err());
}

//! A PQ epoch refuses threshold authority, and its seat readiness closes before the opening.
//! Both cases start from the signed PQ genesis. No authorization or attempt is seeded into State.
use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    state::validator_committee::{
        current_authority, tests::fixture_with_native_selection, validate_beacon_finalization,
    },
};
use iroha_data_model::{
    block::BlockHeader,
    nexus::{AdmitValidatorCommitteeSeatV1, PrepareValidatorCommitteeCredentialsV1},
};

/// Require a completed refusal with its exact reason. A deferral would be retried instead.
fn assert_rejected<T: std::fmt::Debug>(result: Result<T, Attempt<String>>, expected: &str) {
    match result {
        Err(Attempt::Rejected(reason)) => assert_eq!(reason, expected),
        other => panic!("expected the refusal `{expected}`, got {other:?}"),
    }
}

/// Header of the next block, assembled from one ordinary paid transaction.
fn next_header(chain: &CertifiedTestChain) -> BlockHeader {
    let work = Log::new(iroha_logger::Level::INFO, "committee refusal".to_owned());
    chain
        .proposal_entrypoints(vec![paid(chain, 4, work.into())])
        .header()
}

#[test]
fn pq_epoch_refuses_threshold_commands_and_transcripts() {
    run(refuse_threshold_authority);
}

fn refuse_threshold_authority() {
    let (chain, _) = funded(World::new);
    let (authority, authorization) = current_authority(&chain.state().view()).unwrap();
    assert_eq!(authorization.beacon, BeaconEpochBindingV1::PqV1);
    // A genuine BLS ceremony and its seat proofs, bound to this network.
    let fixture = fixture_with_native_selection(
        4,
        chain.network_id(),
        chain.committed(1).block_hash(),
        [0x31; 32],
    );
    let preparation = &fixture.transition.preparation;
    let transition_id = preparation.transition_id().unwrap();
    let target_epoch = preparation.target_epoch;
    let credentials = fixture.transition.credentials.unwrap();
    let record = fixture
        .world
        .view()
        .global_beacon_key_sessions()
        .get(&credentials.beacon.session_id)
        .unwrap()
        .clone();
    record.validate().unwrap();

    let header = next_header(&chain);
    let mut block = chain.state().block(header);
    let mut tx = block.transaction();
    for command in [
        ValidatorCommitteeOperationV1::PrepareCredentials(PrepareValidatorCommitteeCredentialsV1 {
            transition_id,
            target_epoch,
            credentials,
        }),
        ValidatorCommitteeOperationV1::AdmitSeat(AdmitValidatorCommitteeSeatV1 {
            transition_id,
            target_epoch,
            readiness: fixture.transition.readiness[0].clone(),
        }),
    ] {
        assert_rejected(
            tx.apply_validator_committee_operation(&account(&operator(0)), command),
            "committee command differs from the signed beacon protocol",
        );
    }
    // The roster is the real incumbent one, so only the epoch's beacon policy can refuse here.
    assert_rejected(
        validate_beacon_finalization(&tx, &record, &authority.validators),
        "PQ epochs cannot install threshold transcripts",
    );
    let world = tx.world();
    assert_eq!(world.validator_committee_transitions().iter().count(), 0);
    assert_eq!(world.global_beacon_key_sessions().iter().count(), 0);
}

#[test]
fn pq_readiness_is_refused_after_the_freeze() {
    run(refuse_late_readiness);
}

fn refuse_late_readiness() {
    /// Last height of the epoch that prepares the replacement committee.
    const BOUNDARY: u64 = FIRST - 1;
    let (mut chain, _) = funded(World::new);
    let scratch = tempfile::tempdir().unwrap();
    let directory =
        |name: &str| PrivateDirectory::open_or_create(scratch.path().join(name)).unwrap();
    let inbox = directory("input");
    chain
        .state()
        .attach_pq_beacon_inbox(inbox.retain().unwrap(), directory("committed"))
        .unwrap();
    let replacement = target();
    for key in &replacement {
        chain.provision_candidate_custody(key).unwrap();
    }
    let mut producer = NativeBeaconProducer::new(chain.instance(), None, None);
    // Three seats acknowledge at H7. The fourth holds back a valid acknowledgement.
    for height in 2..BOUNDARY - 2 {
        let seats = if height == EPOCH + 1 { 3 } else { 4 };
        run_epoch_step(&mut chain, &mut producer, &inbox, &replacement[..seats]);
    }
    let frozen = transition(&chain);
    assert_eq!(frozen.pq_readiness.len(), 3);
    let late = readiness_command(&frozen.preparation, 3, &replacement[3]);
    let submit = |chain: &CertifiedTestChain| {
        let mut block = chain.state().block(next_header(chain));
        let mut tx = block.transaction();
        let result = tx.apply_validator_committee_operation(&account(&operator(3)), late.clone());
        let recorded = tx
            .world()
            .validator_committee_transitions()
            .get(&2)
            .unwrap()
            .pq_readiness
            .len();
        (result, recorded)
    };

    // B-2 is the last block that records it. This overlay is discarded.
    assert_eq!(chain.height() + 1, BOUNDARY - 2);
    let (result, recorded) = submit(&chain);
    result.unwrap();
    assert_eq!(recorded, 4);
    run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);

    // At B-1 the same signed acknowledgement could react to the opening.
    assert_eq!(chain.height() + 1, BOUNDARY - 1);
    let (result, recorded) = submit(&chain);
    assert_rejected(result, "PQ readiness arrived after the freeze");
    assert_eq!(recorded, 3);
    assert_eq!(transition(&chain), frozen);
}

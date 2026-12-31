//! C2 prepaid availability requires a spendable advance in the invited wallet.
use super::*;
use crate::{beacon, governance::parliament::seed_npos_sortition_cadence_for_tests};
use CivicActionV1 as Act;
use ServiceActionV1 as Service;
use iroha_data_model::isi::error::AssetTransferAdmissionError;
use journal::Replay;

fn campaign() -> (State, MandateV1, ParticipationTermsV1) {
    let (mut m, initial) = civic_replay::setup();
    let terms = ParticipationTermsV1 {
        campaign: [8; 32],
        cutoff: 11,
        slot: 19,
        maturity: 100,
        withdrawal_delay: 2,
        registration_floor: 100,
        election_floor: 100,
        tenure: 2,
        required_services: 1,
        backing_terms: [9; 32],
        invitations: 4,
        alternates: 0,
        cohort_floor: 2,
        costs: ServiceCostsV1 {
            time: 1,
            relief: 1,
            access: 1,
            travel: 1,
            translation: 1,
        },
        advance: 1,
        seal_from: 21,
        service_end: 31,
        erase_from: 34,
        panel: PanelRuleV1::Binding,
    };
    let mut policy = initial.policy().clone();
    policy.experiment = Some(terms);
    m.civic_policy = Some(frame(&policy).unwrap());
    let (state, m) = fixture(m, Mintable::Not);
    let mut block = at(&state, 10);
    let mut tx = block.transaction_for_callback_testing();
    seed_npos_sortition_cadence_for_tests(&mut tx, 20);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    (state, m, terms)
}

fn command(action: &Act) -> ActionV1 {
    ActionV1::Civic(frame(action).unwrap())
}

fn operation(m: &MandateV1, replay: &Replay, action: ActionV1) -> OperationV1 {
    let prior = replay.book.revision;
    facility_op(m, u8::try_from(prior + 1).unwrap(), prior, action)
}

fn run(
    state: &State,
    m: &MandateV1,
    replay: &mut Replay,
    who: u8,
    h: u64,
    action: ActionV1,
) -> Vec<Cash> {
    let op = operation(m, replay, action);
    dispatch(state, h, &actor(who), &op).unwrap();
    let view = state.view();
    let world = view.world();
    let result = receipt(world, op.operation).unwrap().unwrap();
    let entry: Entry = decode(
        world
            .economic_records()
            .get(&entry_key(m.facility, replay.book.entries + 1))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(entry.request, op);
    assert_eq!(entry.signer, actor(who));
    replay
        .verify(world, state.network_id_ref(), m, &entry, &result)
        .unwrap();
    assert_eq!(replay.civic, civic_observation(world, m.facility).unwrap());
    assert_eq!(
        Some(&replay.book),
        read::<Book>(world, "book", m.facility).unwrap().as_ref()
    );
    entry.cash
}

const VOLUNTEERS: [u8; 4] = [8, 9, 12, 17];

fn invitations(state: &State, m: &MandateV1, t: ParticipationTermsV1) -> Replay {
    let mut replay = Replay::new(m, 9).unwrap();
    run(state, m, &mut replay, 1, 10, ActionV1::FundAdministration);
    // All volunteers are independently confirmed, qualified through the slot,
    // and from groups distinct from the funder and the two reviewers.
    for i in [6].into_iter().chain(VOLUNTEERS) {
        let row = AccreditationV1 {
            holder: OfficerV1 {
                account: actor(i),
                group: [i; 32],
            },
            subject: [i; 32],
            evidence: [i; 32],
            service_eligible: true,
            completed_services: 2,
            delegate: None,
            valid_through: t.maturity,
        };
        for (who, step) in [
            (20, Act::Accredit(row.clone())),
            (i, Act::Accept(row.clone())),
            (21, Act::Confirm(row)),
        ] {
            run(state, m, &mut replay, who, 10, command(&step));
        }
    }
    let fund = command(&Act::Service(Service::Fund));
    assert_eq!(
        run(state, m, &mut replay, 6, t.cutoff, fund),
        [Cash::Lock(20)]
    );
    for i in VOLUNTEERS {
        run(
            state,
            m,
            &mut replay,
            i,
            t.cutoff,
            command(&Act::Service(Service::Enroll)),
        );
    }
    let (key, pulse) = beacon::signed_persisted_pulse_fixture_for_world(
        *state.network_id_ref(),
        t.slot,
        &state.ivm_execution_budget(),
    );
    let mut block = at(state, t.slot);
    block
        .world
        .install_global_beacon_fixture_for_testing(key, pulse, &beacon::pulse_context_fixture_v1())
        .unwrap();
    block.commit_world_overlay_for_testing().unwrap();
    run(state, m, &mut replay, 6, t.slot, command(&Act::RecordDraw));
    replay
}

#[test]
fn blocked_service_advance_does_not_count_as_prepaid_availability() {
    let (state, m, t) = campaign();
    let mut replay = invitations(&state, &m, t);
    let roster = replay.civic.as_ref().unwrap();
    let (prepaid, ordinary): (Vec<_>, _) = VOLUNTEERS.into_iter().partition(|&i| {
        let (advance, alternate) = roster.service_invitation(&actor(i)).unwrap();
        assert!(!alternate);
        advance
    });
    assert_eq!((prepaid.len(), ordinary.len()), (2, 2));
    let who = prepaid[0];
    let wallet = actor(who);
    let receive = command(&Act::Service(Service::ReceiveAdvance));
    let op = operation(&m, &replay, receive.clone());
    assert_eq!(
        dispatch(&state, t.slot, &actor(ordinary[0]), &op),
        Err(refusal(R::Closed))
    );
    limit_holding(&state, t.slot, &m, who, Some(0));
    assert!(matches!(
        dispatch(&state, t.slot, &wallet, &op),
        Err(Error::AssetTransferAdmission(
            AssetTransferAdmissionError::HoldingLimitExceeded(_)
        ))
    ));
    for answer in [Service::Available, Service::Decline] {
        let reply = operation(&m, &replay, command(&Act::Service(answer)));
        assert_eq!(
            dispatch(&state, t.slot, &wallet, &reply),
            Err(refusal(R::Pending))
        );
    }
    {
        let view = state.view();
        let world = view.world();
        assert!(receipt(world, op.operation).unwrap().is_none());
        assert_eq!(claimable(world, m.facility, &wallet), Ok(0));
        assert_eq!(replay.civic, civic_observation(world, m.facility).unwrap());
        assert_eq!(
            Some(&replay.book),
            read::<Book>(world, "book", m.facility).unwrap().as_ref()
        );
        assert_eq!(replay.book.civic_balance, 20);
    }
    // The first failed attempt consumed neither the operation ID nor the money.
    limit_holding(&state, t.slot + 1, &m, who, None);
    assert_eq!(
        run(&state, &m, &mut replay, who, t.slot + 1, receive),
        [Cash::Advance(wallet.clone(), 1)]
    );
    run(
        &state,
        &m,
        &mut replay,
        who,
        t.slot + 1,
        command(&Act::Service(Service::Available)),
    );
    assert_eq!(
        (replay.book.civic_balance, replay.book.civic_reserved),
        (19, 0)
    );
    assert_eq!(
        run(
            &state,
            &m,
            &mut replay,
            6,
            t.service_end + 1,
            command(&Act::Service(Service::Refund))
        ),
        [Cash::Refund(actor(6), 19)]
    );
    assert_eq!(replay.book.civic_balance, 0);
    let report = replay
        .civic
        .unwrap()
        .participation_report_at(t.service_end + 1)
        .unwrap();
    assert_eq!((report.prepaid.paid, report.prepaid.available), (1, 1));
    let id = AssetId::new(m.currency.asset.clone(), wallet);
    let view = state.view();
    let balance: Quantity = view.world().assets().get(&id).unwrap().as_ref().clone();
    assert_eq!(balance, Quantity::from(1_u64));
}

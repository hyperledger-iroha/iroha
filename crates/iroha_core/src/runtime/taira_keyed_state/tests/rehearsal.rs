//! The copied-State rehearsal takes the same steps as the certified route and names what lapses.

use super::*;

/// The diagnostic names the rule `activate_due` applies, on the same World.
#[test]
fn the_lapse_reason_names_the_rule_activation_applies() {
    use crate::runtime::change_set::lapse_reason;
    let mut fixture = time_ironwood_chain();
    let certificate = sign(plan(&fixture, 5));
    let change = certificate.plan.change_set.clone();
    let id = change.id().unwrap();
    let height = change.effective_height;
    schedule(&mut fixture, certificate).expect("scheduled");
    let committee = committee(&fixture);
    let reasons = |fixture: &mut Fixture| {
        let committee = committee.clone();
        with_transaction(fixture, move |tx| {
            (
                lapse_reason(&tx.world, id, height, u64::MAX, &committee),
                lapse_reason(&tx.world, id, height + 1, u64::MAX, &committee),
                lapse_reason(
                    &tx.world,
                    ChangeSetId([0x79; 32]),
                    height,
                    u64::MAX,
                    &committee,
                ),
            )
        })
    };
    let (unattested, other_height, unknown) = reasons(&mut fixture);
    assert!(unattested.unwrap().contains("attested"));
    // A certified plan has exactly one support height. The next height is
    // outside that window even when the same committee remains in office.
    assert_eq!(
        other_height,
        Some(format!(
            "height {} is outside its support window",
            height + 1
        ))
    );
    assert!(unknown.unwrap().contains("not recorded"));
    attest_all(&mut fixture, &change);
    let (attested, _, _) = reasons(&mut fixture);
    assert_eq!(attested, None, "a ready change set has no lapse reason");
    advance_to(&mut fixture, height);
    assert_eq!(
        status(&fixture, &change),
        ChangeSetStatusV1::Activated(height)
    );
    let (spent, _, _) = reasons(&mut fixture);
    assert!(spent.unwrap().contains("not scheduled"));
}

#[test]
fn the_rehearsal_takes_both_steps_in_a_discarded_overlay_and_changes_nothing() {
    let mut fixture = time_ironwood_chain();
    let state = std::sync::Arc::clone(fixture.chain.state());
    let tip = state.view().native_execution_tip().unwrap();
    let before = state.verify_world_state_accumulator().unwrap();

    let report = state.rehearse_taira_keyed_state().expect("rehearsal");
    assert_eq!(report.route, "certificate");
    assert_eq!(report.predecessor, CANDIDATE_TIME_IRONWOOD);
    assert_eq!(report.parent_height, tip.height());
    let [adoption, cutover] = report.steps.as_slice() else {
        panic!("two steps: {:?}", report.steps);
    };
    assert_eq!(adoption.step, "kernel_adoption");
    assert_eq!(cutover.step, "profile_cutover");
    for step in [adoption, cutover] {
        assert!(step.activated, "{}", step.status);
        assert_eq!(step.lapse_reason, None);
        assert!(step.plan_bytes.is_some_and(|bytes| bytes > 0));
        assert_eq!(step.lane_policy_schedule, "admitted");
        assert!(
            step.lane_policy_attestation_unscheduled
                .contains("requires a governance module"),
            "{}",
            step.lane_policy_attestation_unscheduled,
        );
        assert_eq!(step.lane_policy_attestation_scheduled, "admitted");
        assert_eq!(step.published_digest.len(), 64);
        assert_eq!(step.resulting_kernel, adoption_kernel_id().to_string());
    }
    assert_eq!(adoption.published_definitions, 1);
    assert_eq!(adoption.effective_height, tip.height() + 2);
    assert_eq!(cutover.effective_height, tip.height() + 3);
    assert!(report.keyed_selected);
    assert_eq!(report.capture_error, None);
    let capture = report.capture.as_ref().expect("captured");
    assert!(capture.second_capture_matches);
    assert!(capture.rows > 0);
    assert_eq!(capture.keyed_state_root.len(), 64);
    assert!(
        capture
            .cells
            .iter()
            .any(|cell| cell.table == "state.nexus" && cell.blake3.len() == 64),
        "{:?}",
        capture.cells,
    );
    assert!(capture.execution_pool.limit_bytes > 0);
    assert!(
        capture.execution_pool.reserved_with_both_images_bytes
            >= capture.execution_pool.reserved_before_bytes
    );
    assert!(
        report.lifecycle_lineage.starts_with("active=true"),
        "{}",
        report.lifecycle_lineage,
    );
    assert_eq!(report.committed_world_after, report.committed_world_before);
    assert!(!report.state_published);

    // The same State rehearses to the same root: the report is comparable across seats.
    let again = state.rehearse_taira_keyed_state().expect("rehearsal");
    assert_eq!(
        again.capture.as_ref().unwrap().keyed_state_root,
        capture.keyed_state_root,
    );
    assert_eq!(
        again.capture.as_ref().unwrap().schema_digest,
        capture.schema_digest
    );

    // Nothing was committed.
    assert_eq!(state.verify_world_state_accumulator().unwrap(), before);
    assert_eq!(state.view().native_execution_tip(), Some(tip));
    {
        let view = state.view();
        assert_eq!(
            view.world().runtime_selection().id().unwrap().to_string(),
            CANDIDATE_TIME_IRONWOOD,
        );
        for step in STEPS {
            assert!(retained_certificate(view.world(), step).unwrap().is_none());
        }
        assert_eq!(
            capture.schema_digest,
            hex::encode({
                let published = PublishedDefinitions(view.world().runtime_definitions());
                let selection = view.world().runtime_selection();
                let (_, first) = keyed_state::taira_next_change_set(
                    fixture.chain.network_id(),
                    selection,
                    &published,
                    10,
                    [1; 32],
                )
                .unwrap();
                let adopted = first.apply(selection, &published).unwrap();
                let mut definitions: BTreeMap<_, _> = view
                    .world()
                    .runtime_definitions()
                    .iter()
                    .map(|(id, descriptor)| (*id, descriptor.clone()))
                    .collect();
                definitions.extend(adopted.published);
                let (_, second) = keyed_state::taira_next_change_set(
                    fixture.chain.network_id(),
                    &adopted.selection,
                    &definitions,
                    20,
                    [2; 32],
                )
                .unwrap();
                let keyed = second.apply(&adopted.selection, &definitions).unwrap();
                keyed_state::schema_digest(&keyed.selection).unwrap()
            }),
        );
    }

    // A direct grant of the name the cutover activates is reported as the cutover's lapse.
    let holder = account(6);
    let permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::query::CanReadStateRow {
            table: "world.assets".into(),
            key_hex: "00af".into(),
        }
        .into();
    let time = fixture.next_time_ms();
    fixture.chain.setup_world_at(time, move |tx| {
        tx.world
            .account_permissions
            .insert(holder, std::collections::BTreeSet::from([permission]));
    });
    let time = fixture.next_time_ms();
    fixture.chain.commit_at(time, Vec::new());
    let blocked = state.rehearse_taira_keyed_state().expect("rehearsal");
    let [adoption, cutover] = blocked.steps.as_slice() else {
        panic!("two steps: {:?}", blocked.steps);
    };
    assert!(adoption.activated);
    assert!(!cutover.activated);
    assert!(
        cutover
            .lapse_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("CanReadStateRow")),
        "{:?}",
        cutover.lapse_reason,
    );
    assert!(!blocked.keyed_selected);
    assert!(blocked.capture.is_none());
}

#[test]
fn the_rehearsal_takes_the_cutover_alone_after_the_adoption_and_refuses_other_states() {
    let mut fixture = time_ironwood_chain();
    take_step(&mut fixture);
    let report = fixture
        .chain
        .state()
        .rehearse_taira_keyed_state()
        .expect("rehearsal");
    let [cutover] = report.steps.as_slice() else {
        panic!("one step: {:?}", report.steps);
    };
    assert_eq!(cutover.step, "profile_cutover");
    assert!(cutover.activated, "{:?}", cutover.lapse_reason);
    assert!(report.keyed_selected);
    assert!(report.capture.is_some_and(|c| c.second_capture_matches));

    // Once the State is keyed there is nothing to rehearse, as on a State that never was Taira's.
    take_step(&mut fixture);
    assert!(keyed_state::selected(&selected(&fixture)));
    assert!(fixture.chain.state().rehearse_taira_keyed_state().is_err());
    let baseline = Fixture::new();
    assert!(baseline.chain.state().rehearse_taira_keyed_state().is_err());
}

/// Public Taira approves its steps through SORA Parliament, which no certificate covers. This
/// chain commits the notice and support window that network committed.
#[test]
fn a_parliament_network_rehearses_the_proposals_its_parliament_would_enact() {
    use crate::{
        runtime::catalog::{
            additions::PARLIAMENT_ANONYMOUS,
            parliament_runtime_enactment::require_production_support,
        },
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_data_model::parameter::{Parameter, runtime_upgrade_policy::RuntimeUpgradePolicyV1};

    let notice = RuntimeNoticeV1 {
        blocks: 1,
        ms: 1_800_000,
        approval_cushion_ms: 0,
    };
    let policy = RuntimeUpgradePolicyV1 {
        activation: notice,
        disable: notice,
        support_window_blocks: 3_600.try_into().unwrap(),
    };
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.to_custom_parameter().unwrap()));
    let mut chain = CertifiedTestChain::start(config)
        .map_err(|failure| failure.error)
        .expect("the certified chain starts");
    chain.commit_at(1_001, Vec::new());
    let state = std::sync::Arc::clone(chain.state());

    // No one can approve a proposal before the network has its Parliament.
    let refusal = state.rehearse_taira_keyed_state().unwrap_err();
    assert!(refusal.contains("Time and Ironwood"), "{refusal}");
    assert!(refusal.contains("Parliament"), "{refusal}");

    chain.schedule_catalog_service_for_test(PARLIAMENT_ANONYMOUS.module, 1_002);
    chain.commit_at(1_003, Vec::new());
    chain.commit_at(1_004, Vec::new());
    let selection = state.view().world().runtime_selection().clone();
    require_production_support(&selection).expect("the Parliament is active");
    let before = state.verify_world_state_accumulator().unwrap();

    let report = state.rehearse_taira_keyed_state().expect("rehearsal");
    assert_eq!(report.route, "parliament");
    assert_eq!(report.predecessor, selection.id().unwrap().to_string());
    let [adoption, cutover] = report.steps.as_slice() else {
        panic!("two steps: {:?}", report.steps);
    };
    assert_eq!(adoption.step, "kernel_adoption");
    assert_eq!(cutover.step, "profile_cutover");
    for step in [adoption, cutover] {
        assert!(step.activated, "{:?}", step.lapse_reason);
        assert_eq!(step.plan_bytes, None);
        for verdict in [
            &step.lane_policy_schedule,
            &step.lane_policy_attestation_unscheduled,
            &step.lane_policy_attestation_scheduled,
        ] {
            assert_eq!(verdict, "not rehearsed");
        }
    }
    // The first step is the change set an operator would draft for the same height.
    let drafted = {
        let view = state.view();
        keyed_state::next_change_set(
            chain.network_id(),
            view.world().runtime_selection(),
            &PublishedDefinitions(view.world().runtime_definitions()),
            adoption.effective_height,
            [0x52; 32],
        )
        .unwrap()
    };
    assert_eq!(adoption.change_set, drafted.id().unwrap().to_string());
    assert!(report.keyed_selected);
    assert_eq!(report.capture_error, None);
    assert!(report.capture.is_some_and(|c| c.second_capture_matches));

    // Nothing was committed: the network still has to approve both steps.
    assert_eq!(state.verify_world_state_accumulator().unwrap(), before);
    let view = state.view();
    assert_eq!(view.world().runtime_selection(), &selection);
    let change_sets: Vec<_> = view
        .world()
        .runtime_change_sets()
        .iter()
        .map(|(id, _)| id.to_string())
        .collect();
    assert!(!change_sets.contains(&adoption.change_set));
    assert!(!change_sets.contains(&cutover.change_set));
}

/// A seat whose execution pool cannot hold the captures defers the cutover block. It neither
/// rejects the block nor selects anything, and the same certified proposal executes once the pool
/// is raised: a small pool costs a seat its vote at that height, not the network its agreement.
#[test]
fn a_pool_too_small_for_the_captures_defers_the_cutover_block_and_a_larger_one_commits_it() {
    use crate::sumeragi::test_chain::Signers;

    let mut fixture = time_ironwood_chain();
    take_step(&mut fixture);
    let state = std::sync::Arc::clone(fixture.chain.state());
    // What the two captures keep charged on this State, measured before the cutover is scheduled.
    let sizing = state
        .rehearse_taira_keyed_state()
        .expect("rehearsal")
        .capture
        .expect("captured")
        .execution_pool;
    let retained =
        usize::try_from(sizing.reserved_with_both_images_bytes - sizing.reserved_before_bytes)
            .unwrap();

    let cutover = sign(plan(&fixture, 5));
    let change = cutover.plan.change_set.clone();
    schedule(&mut fixture, cutover).expect("scheduled");
    attest_all(&mut fixture, &change);
    advance_to(&mut fixture, change.effective_height - 1);
    let adopted = selected(&fixture);

    // The next block is the cutover block. One image alone is half of what both keep charged, so
    // a quarter of it above the pool's present level cannot hold the first capture.
    let time = fixture.next_time_ms();
    let proposal = fixture.chain.proposal(Some(time), Vec::new());
    let available = fixture
        .chain
        .author_proposal(proposal, iroha_sumeragi::types::ControlWitness::default());
    let pool = state.ivm_execution_budget();
    let configured = pool.limit_bytes();
    pool.set_limit_bytes(pool.reserved_bytes() + retained / 4);
    let refusal = fixture
        .chain
        .begin_available_proposal(available.clone())
        .err()
        .expect("the small pool cannot execute the cutover block");
    assert!(
        !refusal.contains("native rejection: Some"),
        "a local refusal is no verdict on the block: {refusal}",
    );
    assert_eq!(fixture.chain.height(), change.effective_height - 1);
    assert_eq!(selected(&fixture), adopted);
    assert_eq!(status(&fixture, &change), ChangeSetStatusV1::Scheduled);

    // The same original proposal executes under the configured pool and selects the profile.
    pool.set_limit_bytes(configured);
    fixture
        .chain
        .begin_available_proposal(available)
        .expect("the same proposal executes once the pool holds the captures")
        .publish(Signers::Quorum)
        .expect("the original execution publishes");
    assert_eq!(fixture.chain.height(), change.effective_height);
    assert_eq!(
        status(&fixture, &change),
        ChangeSetStatusV1::Activated(change.effective_height),
    );
    assert!(keyed_state::selected(&selected(&fixture)));
    state
        .verify_replayed_state_commitment()
        .expect("keyed State reproduces");
}

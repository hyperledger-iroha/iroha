//! Scheduling binds the support interval at approval while retaining the proposal's notice.

use super::*;
use crate::{
    runtime::{
        catalog::additions::KAGEMUSHA_SPARTAN, keyed_state::KeyedStateStep,
        taira_activation::AdmittedSchedule,
    },
    state::{State, StateTransaction, World},
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope, governance::types::RuntimeUpgradeProposal,
};
use iroha_test_samples::ALICE_ID;

fn fixture() -> State {
    State::new_for_testing(
        World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    )
}

fn policy(blocks: u64, width: u64) -> RuntimeUpgradePolicyV1 {
    RuntimeUpgradePolicyV1 {
        support_window_blocks: NonZeroU64::new(width).unwrap(),
        ..test_support::short_policy(blocks)
    }
}

fn proposal(change: &ChangeSetV1) -> RuntimeUpgradeProposal {
    RuntimeUpgradeProposal {
        proposal_operator: ALICE_ID.clone(),
        action: RuntimeUpgradeActionV1::Schedule(change.clone()),
        notice: test_support::short_policy(2).disable,
        proposed_ms: 1,
    }
}

fn global(tx: &mut StateTransaction<'_, '_>) {
    tx.world
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Global,
        ))
        .unwrap();
}

#[test]
fn axt_governed_universal_receipts_need_disable_notice_and_all_supporters() {
    use crate::{
        runtime::{self, attestation::sign_support},
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
    };
    use iroha_data_model::{parameter::Parameter, runtime::axt_source_receipts as receipts};

    // Both scheduling probes extend the same certified keyed prefix. Keep each
    // probe in a private overlay so neither changes the other's predecessor.
    let mut world = World::new();
    runtime::keyed_state::install_for_test(&mut world);
    let mut rules = policy(2, 1);
    rules.disable.blocks = 5;
    let mut config = TestChainConfig::new(world, 1_000);
    config.clock_bootstrap_in_genesis = true;
    config
        .genesis_parameters
        .push(Parameter::Custom(rules.to_custom_parameter().unwrap()));
    let mut chain = CertifiedTestChain::start(config).unwrap();
    for height in 2..=4 {
        chain.commit_at(height * 1_000, Vec::new());
    }
    let header = chain.proposal(Some(10_000), Vec::new()).header();
    assert_eq!(header.height().get(), 5);
    let signers = fixture_keys();
    let committee = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect::<Vec<_>>();
    assert_eq!(committee.len(), 4);
    for supporters in [3, 4] {
        let mut block = chain.state().block(header);
        let mut tx = block.transaction();
        let draft = |height| {
            runtime::draft_addition(
                &tx.world,
                tx.network_id,
                receipts::MODULE,
                height,
                [0xA7; 32],
            )
            .unwrap()
        };
        let short = proposal(&draft(9));
        assert!(admit_proposal(&short.action, Some(&[]), &tx).is_err());
        assert!(anonymous::admit_proposal(&short.action, &[], &tx).is_err());
        let change = draft(10);
        let id = change.id().unwrap();
        let mut approved = proposal(&change);
        let admitted = admit_proposal(&approved.action, Some(&[]), &tx).unwrap();
        assert_eq!(
            anonymous::admit_proposal(&approved.action, &[], &tx).unwrap(),
            admitted
        );
        (approved.notice, approved.proposed_ms) = admitted;
        assert_eq!(approved.notice, rules.disable);
        enact(&mut tx, &approved).unwrap();
        for signer in &signers[..supporters] {
            let signed = sign_support(
                &tx.world,
                &committee,
                chain.height(),
                id,
                signer,
                [0xA8; 32],
            )
            .unwrap();
            crate::runtime::change_set::attest(&mut tx, signed).unwrap();
        }
        activate_due(&mut tx.world, 9, 11_000, &committee).unwrap();
        assert_eq!(
            tx.world.runtime_selection.get().id().unwrap(),
            change.predecessor
        );
        activate_due(&mut tx.world, 10, 12_000, &committee).unwrap();
        let selected = tx.world.runtime_selection.get();
        let record = tx.world.runtime_change_sets.get(&id).unwrap();
        assert_eq!(record.attestations.len(), supporters);
        assert_eq!(
            receipts::selected(
                selected,
                &PublishedDefinitions(&tx.world.runtime_definitions)
            )
            .unwrap(),
            supporters == 4
        );
        if supporters == 4 {
            assert_eq!(record.status, ChangeSetStatusV1::Activated(10));
            assert_eq!(selected.id().unwrap(), change.successor);
        } else {
            assert_eq!(record.status, ChangeSetStatusV1::Lapsed(10));
            assert_eq!(selected.id().unwrap(), change.predecessor);
        }
    }
}

#[test]
fn approval_freezes_the_current_width_and_keeps_the_original_notice() {
    for anonymous in [false, true] {
        let state = fixture();
        let mut block = state.block(header_at(5));
        let mut tx = block.transaction();
        global(&mut tx);
        let change = test_support::deprecate_baseline_bundle(tx.network_id, 10);
        let mut proposed = proposal(&change);
        let original = policy(2, 3);
        test_support::commit_policy(&mut tx, &original);
        (proposed.notice, proposed.proposed_ms) = if anonymous {
            anonymous::admit_proposal(&proposed.action, &[], &tx).unwrap()
        } else {
            admit_proposal(&proposed.action, None, &tx).unwrap()
        };
        assert_eq!(proposed.notice, original.disable);
        let approval = policy(20, 4);
        test_support::commit_policy(&mut tx, &approval);
        if anonymous {
            anonymous::enact(&mut tx, &proposed).unwrap();
        } else {
            enact(&mut tx, &proposed).unwrap();
        }
        test_support::commit_policy(&mut tx, &policy(30, 5));
        let record = tx
            .world
            .runtime_change_sets
            .get(&change.id().unwrap())
            .unwrap();
        assert_eq!(record.notice, original.disable);
        assert_eq!(record.support_window_blocks, approval.support_window_blocks);
        assert_eq!(record.support_window_end(), Some(14));
    }
}

#[test]
fn ordinary_and_anonymous_proposal_and_approval_check_the_exclusive_end() {
    for anonymous in [false, true] {
        let state = fixture();
        let mut block = state.block(header_at(5));
        let mut tx = block.transaction();
        global(&mut tx);
        let late = test_support::deprecate_baseline_bundle(tx.network_id, u64::MAX - 1);
        let last = test_support::deprecate_baseline_bundle(tx.network_id, u64::MAX - 2);
        let invalid = proposal(&late);
        let valid = proposal(&last);
        test_support::commit_policy(&mut tx, &policy(2, 1));
        if anonymous {
            anonymous::admit_proposal(&invalid.action, &[], &tx).unwrap();
        } else {
            admit_proposal(&invalid.action, None, &tx).unwrap();
        }
        test_support::commit_policy(&mut tx, &policy(2, 2));
        if anonymous {
            assert!(anonymous::admit_proposal(&invalid.action, &[], &tx).is_err());
            assert!(anonymous::enact(&mut tx, &invalid).is_err());
            anonymous::admit_proposal(&valid.action, &[], &tx).unwrap();
            anonymous::enact(&mut tx, &valid).unwrap();
        } else {
            assert!(admit_proposal(&invalid.action, None, &tx).is_err());
            assert!(enact(&mut tx, &invalid).is_err());
            admit_proposal(&valid.action, None, &tx).unwrap();
            enact(&mut tx, &valid).unwrap();
        }
        let rows = &tx.world.runtime_change_sets;
        assert!(rows.get(&late.id().unwrap()).is_none());
        assert_eq!(
            rows.get(&last.id().unwrap()).unwrap().support_window_end(),
            Some(u64::MAX)
        );
    }
}

#[test]
fn certified_boundaries_use_exactly_one_representable_height() {
    // The boundary owner verifies and arms the marker before calling enact. This isolates
    // the scheduling effect from signature verification in the certified-chain tests.
    for marker in [
        (Some(AdmittedSchedule::TimeIronwood([1; 32])), None),
        (Some(AdmittedSchedule::ReadScope([2; 32])), None),
        (Some(AdmittedSchedule::ParliamentBootstrap([3; 32])), None),
        (
            Some(AdmittedSchedule::CompactParliamentBootstrap([6; 32])),
            None,
        ),
        (None, Some((KeyedStateStep::KernelAdoption, [4; 32]))),
        (None, Some((KeyedStateStep::ProfileCutover, [5; 32]))),
    ] {
        let state = fixture();
        let mut block = state.block(header_at(5));
        let mut tx = block.transaction();
        test_support::commit_policy(&mut tx, &policy(2, 4));
        (
            tx.taira_activation_entrypoint,
            tx.taira_keyed_state_entrypoint,
        ) = marker;
        let late = test_support::deprecate_baseline_bundle(tx.network_id, u64::MAX);
        assert!(enact(&mut tx, &proposal(&late)).is_err());
        assert!(
            tx.world
                .runtime_change_sets
                .get(&late.id().unwrap())
                .is_none()
        );
        let last = test_support::deprecate_baseline_bundle(tx.network_id, u64::MAX - 1);
        enact(&mut tx, &proposal(&last)).unwrap();
        let row = tx
            .world
            .runtime_change_sets
            .get(&last.id().unwrap())
            .unwrap();
        assert_eq!(row.support_window_blocks, NonZeroU64::MIN);
        assert_eq!(row.support_window_end(), Some(u64::MAX));
    }
}

#[test]
fn spartan_is_exact_only_on_the_projected_ledger_owner_change() {
    for publish_early in [false, true] {
        let state = fixture();
        let mut block = state.block(header_at(5));
        let mut tx = block.transaction();
        global(&mut tx);
        test_support::commit_policy(&mut tx, &policy(2, 4));
        let mut change = release_catalog()
            .unwrap()
            .activation(
                KAGEMUSHA_SPARTAN.module,
                tx.world.runtime_selection.get(),
                &PublishedDefinitions(&tx.world.runtime_definitions),
                tx.network_id,
                100,
                [9; 32],
            )
            .unwrap();
        if publish_early {
            // An earlier record can publish the incoming owner without binding it.
            let publication = ChangeSetV1 {
                effective_height: 50,
                successor: change.predecessor,
                publish: std::mem::take(&mut change.publish),
                transitions: Vec::new(),
                ..change.clone()
            };
            enact(&mut tx, &proposal(&publication)).unwrap();
            assert_eq!(
                tx.world
                    .runtime_change_sets
                    .get(&publication.id().unwrap())
                    .unwrap()
                    .support_window_blocks
                    .get(),
                4
            );
        }
        anonymous::enact(&mut tx, &proposal(&change)).unwrap();
        assert_eq!(
            tx.world
                .runtime_change_sets
                .get(&change.id().unwrap())
                .unwrap()
                .support_window_blocks
                .get(),
            1
        );
        let following = ChangeSetV1 {
            predecessor: change.successor,
            effective_height: 200,
            publish: Vec::new(),
            transitions: Vec::new(),
            ..change
        };
        enact(&mut tx, &proposal(&following)).unwrap();
        assert_eq!(
            tx.world
                .runtime_change_sets
                .get(&following.id().unwrap())
                .unwrap()
                .support_window_blocks
                .get(),
            4
        );
    }
}

//! The one certificate is exact, once-only and, after activation, the bounded authority of
//! anonymous runtime-upgrade attempts on its own chain.

use iroha_crypto::Signature;
use iroha_data_model::{
    governance::anonymous_ballot::TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
    isi::taira_read_scope::ScheduleTairaReadScopeV1,
    runtime::{
        lifecycle::{
            RestrictionKindV1, RuntimeNoticeV1, SelectionTransitionV1, SupportAttestationV1,
        },
        taira_parliament_bootstrap::{
            TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1, TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        },
    },
};

use super::*;
use crate::runtime::change_set::PublishedDefinitions;
use crate::{
    runtime::catalog::{
        additions::PARLIAMENT_ANONYMOUS, is_baseline_instruction, parliament_runtime_enactment,
    },
    smartcontracts::isi::sorafs_bootstrap::tests::{Fixture, account},
    state::StateTransaction,
    sumeragi::test_chain::fixture_keys,
};

/// A certified chain standing where Taira stood before its Time and Ironwood activation:
/// repaired, with the retained repair certificate.
fn repaired_chain() -> Fixture {
    let mut fixture = Fixture::new();
    let payload = fixture.payload();
    let certificate = fixture.certificate(&payload);
    assert_eq!(fixture.submit(certificate), None);
    let time = fixture.next_time_ms();
    fixture.chain.setup_world_at(time, |tx| {
        tx.world
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ))
            .expect("commit the global root scope");
    });
    fixture.chain.commit_at(time, Vec::new());
    fixture
}

fn plan(fixture: &Fixture) -> TairaParliamentBootstrapPlanV1 {
    let height = fixture.chain.height() + 8;
    let view = fixture.chain.state().view();
    let change_set = crate::runtime::draft_addition(
        view.world(),
        fixture.chain.network_id(),
        PARLIAMENT_ANONYMOUS.module,
        height,
        [0x42; 32],
    )
    .expect("exact change set");
    TairaParliamentBootstrapPlanV1 {
        version: TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1,
        chain_id: view.chain_id.clone(),
        network_id: fixture.chain.network_id(),
        operation_id: [0x43; 32],
        change_set,
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 0,
            approval_cushion_ms: 0,
        },
        committee: crate::state::threshold_key_lifecycle_roster_v1(
            view.world(),
            fixture.chain.height() + 1,
        )
        .expect("roster")
        .iter()
        .map(|peer| peer.public_key().clone())
        .collect::<Vec<_>>()
        .try_into()
        .expect("four validators"),
        expires_at_unix_ms: u64::MAX,
        authorization_digest: TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        release_digest: [0x44; 32],
        source_closure_digest: [0x45; 32],
        runtime_proposer: account(2),
    }
}

fn sign(plan: TairaParliamentBootstrapPlanV1) -> TairaParliamentBootstrapCertificateV1 {
    let frame = norito::encode_canonical(&plan).expect("plan frame");
    let bytes = [
        TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1,
        frame.as_slice(),
    ]
    .concat();
    let signatures = std::array::from_fn(|index| {
        let signer = fixture_keys()
            .into_iter()
            .find(|key| key.public_key() == &plan.committee[index])
            .expect("fixture validator");
        Signature::new(signer.private_key(), &bytes)
    });
    TairaParliamentBootstrapCertificateV1 { plan, signatures }
}

/// Open the next block's transaction, as far as this fixture needs one.
fn with_transaction<T>(
    fixture: &mut Fixture,
    body: impl FnOnce(&mut StateTransaction<'_, '_>) -> T,
) -> T {
    use iroha_data_model::block::BlockHeader;
    let time = fixture.next_time_ms();
    let state = std::sync::Arc::clone(fixture.chain.state());
    let view = state.view();
    let header = BlockHeader::new(
        std::num::NonZeroU64::new(fixture.chain.height() + 1).unwrap(),
        view.latest_block_hash(),
        None,
        time,
        0,
    );
    drop(view);
    let mut block = state.block(header);
    let mut tx = block.transaction();
    let result = body(&mut tx);
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("fixture World effects publish");
    fixture.chain.commit_at(time, Vec::new());
    result
}

fn validate(
    fixture: &Fixture,
    certificate: &TairaParliamentBootstrapCertificateV1,
) -> Result<[u8; 32], ExecutionAttemptError<ValidationFail>> {
    let view = fixture.chain.state().view();
    let height = fixture.chain.height() + 1;
    let committee: Vec<_> = crate::state::threshold_key_lifecycle_roster_v1(view.world(), height)
        .expect("roster")
        .iter()
        .map(|peer| peer.public_key().clone())
        .collect();
    validate_context(
        certificate,
        view.world(),
        &view.chain_id,
        fixture.chain.network_id(),
        height,
        1,
        &committee,
    )
}

/// Submit the certificate through ordinary signed queue and execution admission.
fn schedule(fixture: &mut Fixture, certificate: TairaParliamentBootstrapCertificateV1) {
    let time = fixture.next_time_ms();
    let signed = fixture.chain.sign(
        &crate::smartcontracts::isi::sorafs_provider_admission::test_fixture::key(6),
        [ScheduleTairaParliamentBootstrapV1 { certificate }.into()],
        time - 1,
    );
    assert!(super::super::taira_activation::queue_admits(
        &fixture.chain.state().view(),
        &signed
    ));
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);
}

fn attest_all(fixture: &mut Fixture, change: &ChangeSetV1) {
    let id = change.id().unwrap();
    let height = fixture.chain.height();
    let time = fixture.next_time_ms();
    let view = fixture.chain.state().view();
    let mut record = view
        .world()
        .runtime_change_sets()
        .get(&id)
        .cloned()
        .expect("scheduled record");
    drop(view);
    for key in fixture_keys() {
        let signed = SupportAttestationV1 {
            network: change.network,
            root: change.root,
            change_set: id,
            predecessor: change.predecessor,
            successor: change.successor,
            tested_checkpoint: height,
            valid_from: height,
            valid_until: change.effective_height + 1,
            release: [0x46; 32],
            validator: key.public_key().clone(),
        }
        .sign(key.private_key())
        .unwrap();
        crate::runtime::change_set::record_attestation(&mut record, signed);
    }
    fixture.chain.setup_world_at(time, |tx| {
        tx.world.runtime_change_sets.insert(id, record);
    });
}

fn authority(fixture: &mut Fixture) -> Option<ParliamentNetworkBootstrapV1> {
    with_transaction(fixture, |tx| {
        purpose_authority(&*tx.world, &tx.chain_id, tx.network_id, tx.block_height())
            .expect("readable root scope")
    })
}

#[test]
fn the_wire_stays_outside_the_frozen_baseline() {
    // Registering the schedule changes no historical baseline or predecessor identity: the
    // catalog never turns it into a baseline interface.
    assert!(!is_baseline_instruction(
        ScheduleTairaParliamentBootstrapV1::WIRE_ID
    ));
    assert!(!is_baseline_instruction(
        ScheduleCompactTairaParliamentBootstrapV1::WIRE_ID
    ));
    assert!(!is_baseline_instruction(ScheduleTairaReadScopeV1::WIRE_ID));
    let catalog = super::super::release_catalog().expect("catalog");
    assert!(
        catalog
            .baseline
            .bindings
            .iter()
            .chain(&catalog.lifecycle.bindings)
            .all(|binding| binding.wire_id != ScheduleTairaParliamentBootstrapV1::WIRE_ID)
    );
    assert!(catalog.definitions.values().all(|descriptor| !matches!(
        descriptor,
        iroha_data_model::runtime::definition::DefinitionDescriptorV1::Interface(interface)
            if interface.wire_id == ScheduleTairaParliamentBootstrapV1::WIRE_ID
    )));
}

#[test]
fn the_boundary_refuses_every_changed_context() {
    let fixture = repaired_chain();
    let good = plan(&fixture);
    validate(&fixture, &sign(good.clone())).expect("the exact plan is valid");
    let refused = |plan: TairaParliamentBootstrapPlanV1| {
        assert!(validate(&fixture, &sign(plan)).is_err());
    };
    refused(TairaParliamentBootstrapPlanV1 {
        chain_id: ChainId::from("another-chain"),
        ..good.clone()
    });
    refused(TairaParliamentBootstrapPlanV1 {
        expires_at_unix_ms: 0,
        ..good.clone()
    });
    refused(TairaParliamentBootstrapPlanV1 {
        runtime_proposer: AccountId::new(fixture_keys()[0].public_key().clone()),
        ..good.clone()
    });
    let mut reordered = good.clone();
    reordered.committee.swap(0, 1);
    refused(reordered);
    let mut late = good.clone();
    late.notice.blocks = 100;
    refused(late);
    let mut smaller = good.clone();
    smaller.change_set.publish.pop();
    refused(smaller);
    // Dropping the timed-OVN admission closure is not the authorized change set.
    let mut open = good.clone();
    open.change_set.transitions.retain(|transition| {
        !matches!(
            transition,
            SelectionTransitionV1::Restrict {
                restriction: RestrictionKindV1::AdmissionClosed,
                ..
            }
        )
    });
    refused(open);
    let mut extra = good.clone();
    extra.change_set.qualification = [0x99; 32];
    assert!(
        validate(&fixture, &sign(extra.clone())).is_ok(),
        "qualification is the plan's own evidence commitment",
    );
    extra.change_set.transitions.pop();
    refused(extra);
}

#[test]
fn certificate_requires_exactly_the_definitions_missing_from_the_predecessor_world() {
    let mut fixture = repaired_chain();
    let mut already_published = plan(&fixture);
    let definitions = std::mem::take(&mut already_published.change_set.publish);
    assert!(!definitions.is_empty());
    let certificate = sign(already_published);
    assert!(validate(&fixture, &certificate).is_err());
    let time = fixture.next_time_ms();
    fixture.chain.setup_world_at(time, |tx| {
        for definition in definitions {
            tx.world
                .runtime_definitions
                .insert(definition.id().unwrap(), definition);
        }
    });
    fixture.chain.commit_at(time, Vec::new());
    validate(&fixture, &certificate)
        .expect("the same signed plan exactly matches the new World publication set");
}

#[test]
fn no_other_deployment_holds_the_authority() {
    // Another chain is not Taira: even an activated certificate there confers nothing.
    let mut fixture = repaired_chain();
    assert!(!super::super::taira_activation::is_taira(
        &ChainId::from("another-chain"),
        fixture.chain.network_id()
    ));
    let granted = with_transaction(&mut fixture, |tx| {
        let bootstrap = retain_for_test(tx, account(2), ChangeSetStatusV1::Activated(2));
        (bootstrap, tx.chain_id.clone(), tx.network_id)
    });
    // `retain_for_test` accepted this fixture deployment; another chain label is refused.
    let view = fixture.chain.state().view();
    assert_eq!(
        purpose_authority(view.world(), &granted.1, granted.2, fixture.chain.height())
            .expect("readable"),
        Some(granted.0)
    );
    assert_eq!(
        purpose_authority(
            view.world(),
            &ChainId::from("another-chain"),
            granted.2,
            fixture.chain.height()
        )
        .expect("readable"),
        None
    );
}

#[test]
fn activation_authority_requires_a_readable_exact_record_and_global_root() {
    use iroha_data_model::block::consensus::SumeragiRootScope;
    let mut fixture = repaired_chain();
    let time = fixture.next_time_ms();
    let state = fixture.chain.state();
    let parent = state.view().latest_block_hash();
    let mut block = state.block(iroha_data_model::block::BlockHeader::new(
        std::num::NonZeroU64::new(fixture.chain.height() + 1).unwrap(),
        parent,
        None,
        time,
        0,
    ));
    let mut transaction = block.transaction();
    let tx = &mut transaction;

    let bootstrap = retain_for_test(tx, account(2), ChangeSetStatusV1::Activated(2));
    let original = retained(&*tx.world).unwrap().unwrap();
    let id = original.plan.change_set.id().unwrap();
    let mut record = tx.world.runtime_change_sets.get(&id).unwrap().clone();
    let authority = |tx: &StateTransaction<'_, '_>| {
        purpose_authority(&*tx.world, &tx.chain_id, tx.network_id, tx.block_height())
    };
    assert_eq!(authority(tx).unwrap(), Some(bootstrap));
    assert_eq!(
        purpose_authority(&*tx.world, &tx.chain_id, tx.network_id, 1).unwrap(),
        None
    );
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let deferred = norito::core::with_decode_limits_scope(limits, || authority(tx)).unwrap_err();
    assert!(deferred.decode_refusal().is_some());
    assert_eq!(authority(tx).unwrap(), Some(bootstrap));

    record.notice.blocks += 1;
    tx.world.runtime_change_sets.insert(id, record.clone());
    assert_eq!(authority(tx).unwrap(), None);
    record.notice = original.plan.notice;
    record.support_window_blocks = std::num::NonZeroU64::new(2).unwrap();
    tx.world.runtime_change_sets.insert(id, record.clone());
    assert_eq!(authority(tx).unwrap(), None);
    record.support_window_blocks = std::num::NonZeroU64::MIN;
    record.status = ChangeSetStatusV1::Activated(3);
    tx.world.runtime_change_sets.insert(id, record.clone());
    assert_eq!(authority(tx).unwrap(), None);
    record.status = ChangeSetStatusV1::Activated(2);
    record.change_set.qualification = [0xa0; 32];
    tx.world.runtime_change_sets.insert(id, record.clone());
    assert_eq!(authority(tx).unwrap(), None);
    record.change_set = original.plan.change_set;
    tx.world.runtime_change_sets.insert(id, record);
    let parent_network_id = tx.network_id;
    tx.world
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Dataspace {
                parent_network_id,
                dataspace_id: iroha_model_base::topology::DataSpaceId::new(1),
            },
        ))
        .unwrap();
    assert_eq!(authority(tx).unwrap(), None);
    assert!(!certified_runtime_proposer(tx, &account(2)).unwrap());
}

#[test]
fn the_handler_refuses_without_the_certified_boundary() {
    let mut fixture = repaired_chain();
    let certificate = sign(plan(&fixture));
    let result = with_transaction(&mut fixture, |tx| {
        (ScheduleTairaParliamentBootstrapV1 { certificate }).execute(&account(6), tx)
    });
    assert!(result.is_err());
    let view = fixture.chain.state().view();
    assert_eq!(view.world().runtime_change_sets().iter().count(), 0);
    assert!(retained(view.world()).unwrap().is_none());
}

#[test]
fn one_certificate_schedules_activates_and_then_carries_bounded_authority() {
    let mut fixture = repaired_chain();
    let chain_id = fixture.chain.state().view().chain_id.clone();
    super::super::taira_activation::fixture_deployment::allow(
        &chain_id,
        fixture.chain.network_id(),
    );
    let certificate = sign(plan(&fixture));
    let change = certificate.plan.change_set.clone();
    let id = change.id().unwrap();
    let predecessor = change.predecessor;
    schedule(&mut fixture, certificate.clone());

    // Scheduling selects nothing and confers no authority yet.
    let view = fixture.chain.state().view();
    assert_eq!(view.world().runtime_selection().id().unwrap(), predecessor);
    assert_eq!(
        view.world().runtime_change_sets().get(&id).unwrap().status,
        ChangeSetStatusV1::Scheduled,
    );
    assert!(retained(view.world()).unwrap().is_some());
    drop(view);
    assert_eq!(authority(&mut fixture), None);
    assert!(!with_transaction(&mut fixture, |tx| {
        certified_runtime_proposer(tx, &account(2)).unwrap()
    }));
    // The lane rule recognizes attestations of exactly the certified change set.
    let view = fixture.chain.state().view();
    assert!(
        attests_retained(view.world(), &view.chain_id, fixture.chain.network_id(), id).unwrap()
    );
    assert!(
        !attests_retained(
            view.world(),
            &view.chain_id,
            fixture.chain.network_id(),
            iroha_data_model::runtime::lifecycle::ChangeSetId([0x55; 32])
        )
        .unwrap()
    );
    drop(view);

    // One certificate: a fresh plan for a later height is refused, signed or not.
    let mut again = plan(&fixture);
    again.operation_id = [0x47; 32];
    let error = validate(&fixture, &sign(again)).expect_err("consumed");
    assert!(
        format!("{error:?}").contains("already scheduled"),
        "{error:?}"
    );

    attest_all(&mut fixture, &change);
    while fixture.chain.height() < change.effective_height {
        let time = fixture.next_time_ms();
        fixture.chain.commit_at(time, Vec::new());
    }
    let view = fixture.chain.state().view();
    let successor = view.world().runtime_selection().clone();
    assert_eq!(successor.id().unwrap(), change.successor);
    assert_eq!(
        view.world().runtime_change_sets().get(&id).unwrap().status,
        ChangeSetStatusV1::Activated(change.effective_height),
    );
    assert!(crate::runtime::parliament_anonymous_installed(&successor).unwrap());
    assert_eq!(parliament_runtime_enactment::selected(&successor), Ok(true));
    drop(view);
    fixture
        .chain
        .state()
        .verify_world_state_accumulator()
        .expect("cold capture authenticates the activated World");

    // After activation: the plan-bound authority and the one named proposer, nothing else.
    let expected = ParliamentNetworkBootstrapV1::taira_v1(certificate.plan.id().unwrap());
    assert_eq!(authority(&mut fixture), Some(expected));
    assert!(with_transaction(&mut fixture, |tx| {
        certified_runtime_proposer(tx, &account(2)).unwrap()
    }));
    assert!(!with_transaction(&mut fixture, |tx| {
        certified_runtime_proposer(tx, &account(3)).unwrap()
    }));
    // The consumed authorization stays consumed.
    assert!(validate(&fixture, &certificate).is_err());
}

#[test]
fn a_lapsed_certificate_is_still_consumed_and_grants_nothing() {
    let mut fixture = repaired_chain();
    let chain_id = fixture.chain.state().view().chain_id.clone();
    super::super::taira_activation::fixture_deployment::allow(
        &chain_id,
        fixture.chain.network_id(),
    );
    let certificate = sign(plan(&fixture));
    let change = certificate.plan.change_set.clone();
    let id = change.id().unwrap();
    schedule(&mut fixture, certificate);
    // No attestations: the change set lapses at its height.
    while fixture.chain.height() <= change.effective_height {
        let time = fixture.next_time_ms();
        fixture.chain.commit_at(time, Vec::new());
    }
    let view = fixture.chain.state().view();
    assert!(matches!(
        view.world().runtime_change_sets().get(&id).unwrap().status,
        ChangeSetStatusV1::Lapsed(_)
    ));
    assert_eq!(
        view.world().runtime_selection().id().unwrap(),
        change.predecessor
    );
    drop(view);
    assert_eq!(authority(&mut fixture), None);
    assert!(!with_transaction(&mut fixture, |tx| {
        certified_runtime_proposer(tx, &account(2)).unwrap()
    }));
    let error = validate(&fixture, &sign(plan(&fixture))).expect_err("no replacement");
    assert!(
        format!("{error:?}").contains("already scheduled"),
        "{error:?}"
    );
}

#[test]
fn the_family_activation_never_carries_the_spartan_addition() {
    let fixture = repaired_chain();
    let plan = plan(&fixture);
    let catalog = super::super::release_catalog().expect("catalog");
    for descriptor in &plan.change_set.publish {
        if let iroha_data_model::runtime::definition::DefinitionDescriptorV1::Implementation(
            implementation,
        ) = descriptor
        {
            assert!(!matches!(
                &implementation.code,
                iroha_data_model::runtime::definition::ImplementationCodeV1::Native { module, .. }
                    if module == super::super::catalog::additions::KAGEMUSHA_SPARTAN.module
            ));
        }
    }
    let view = fixture.chain.state().view();
    assert_eq!(
        plan.change_set,
        catalog
            .activation(
                PARLIAMENT_ANONYMOUS.module,
                view.world().runtime_selection(),
                &PublishedDefinitions(view.world().runtime_definitions()),
                fixture.chain.network_id(),
                plan.change_set.effective_height,
                plan.change_set.qualification,
            )
            .unwrap()
    );
}

#[test]
fn only_parliament_recognizes_the_2536_genesis() {
    use iroha_crypto::{Hash, HashOf};
    let chain = ChainId::from("fc56984b-2be7-431d-840e-21514d1883f0");
    let bytes = [
        0x25, 0x36, 0xf5, 0x96, 0x28, 0xad, 0x89, 0x45, 0x1c, 0x8b, 0x54, 0xa4, 0x3a, 0xd3, 0x7d,
        0x59, 0xc7, 0xa0, 0x02, 0x38, 0x1d, 0x38, 0x04, 0x1a, 0x68, 0x26, 0x24, 0x62, 0x4f, 0xfa,
        0xee, 0x5b,
    ];
    let network =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)));
    assert!(is_deployment(&chain, network));
    assert!(!super::super::taira_activation::is_taira(&chain, network));
    assert!(!is_deployment(&ChainId::from("other-chain"), network));
    let foreign =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x61; 32])));
    assert!(!is_deployment(&chain, foreign));
}

#[test]
fn compact_schedule_uses_the_original_boundary_and_spends_the_same_receipt() {
    let mut fixture = repaired_chain();
    let chain_id = fixture.chain.state().view().chain_id.clone();
    super::super::taira_activation::fixture_deployment::allow(
        &chain_id,
        fixture.chain.network_id(),
    );
    let cert = sign(plan(&fixture));
    let compact =
        ScheduleCompactTairaParliamentBootstrapV1::from_certificate(cert.clone()).unwrap();
    assert_eq!(compact.unpack_unverified().unwrap(), cert);
    let mut bad = compact.clone();
    bad.payload.push(0);
    let time = fixture.next_time_ms();
    let signer = crate::smartcontracts::isi::sorafs_provider_admission::test_fixture::key(6);
    let invalid = fixture.chain.sign(&signer, [bad.into()], time - 1);
    assert!(!super::super::taira_activation::queue_admits(
        &fixture.chain.state().view(),
        &invalid
    ));
    let tx = fixture.chain.sign(&signer, [compact.into()], time - 1);
    assert!(super::super::taira_activation::queue_admits(
        &fixture.chain.state().view(),
        &tx
    ));
    assert_eq!(fixture.chain.commit_at(time, vec![tx]), [true]);
    assert_eq!(
        retained(fixture.chain.state().view().world())
            .unwrap()
            .as_ref(),
        Some(&cert)
    );
    let retry = fixture.chain.sign(
        &signer,
        [ScheduleTairaParliamentBootstrapV1 { certificate: cert }.into()],
        time,
    );
    assert!(!super::super::taira_activation::queue_admits(
        &fixture.chain.state().view(),
        &retry
    ));
}

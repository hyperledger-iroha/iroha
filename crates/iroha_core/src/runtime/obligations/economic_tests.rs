//! Real release selections, World transactions and the servicing obligation boundary.

use iroha_data_model::{
    block::{BlockHeader, consensus::SumeragiRootScope},
    governance::{
        anonymous_ballot::{
            ParliamentCandidateTestingPolicyV1, anonymous_governance_attempt_id_v1,
            parliament_ballot_qualified_v1,
        },
        economics::{ActionV1, OperationV1, frame, sample_mandate},
        types::{ProposalContentId, ProposalKind},
    },
    isi::producer_finance::ExecuteEconomicOperationV1,
    parameter::Parameter,
    runtime::definition::{DefinitionId, RestrictionEntryV1, RestrictionV1},
};
use mv::storage::StorageReadOnly as _;

use super::{LiveObligations, binding, can_admit_with_completion, stranded};
use crate::{
    governance::economic_authority::{selected, tests::example},
    runtime::{
        activate_additions_for_testing,
        catalog::{
            additions::{PARLIAMENT_ANONYMOUS, PARLIAMENT_ECONOMICS},
            parliament_runtime_enactment,
        },
        change_set::PublishedDefinitions,
    },
    smartcontracts::{Execute, isi::producer_finance},
    state::{State, StateReadOnly, World, WorldReadOnly},
};

const WIRE: &str = ExecuteEconomicOperationV1::WIRE_ID;

fn fixture() -> State {
    let world = World::default();
    assert!(!selected(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
    assert!(!selected(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    let mut block = world.block();
    block
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Global,
        ))
        .unwrap();
    block
        .set_parameter_for_testing(Parameter::Custom(
            ParliamentCandidateTestingPolicyV1::CANDIDATE_V1
                .to_custom_parameter()
                .unwrap(),
        ))
        .unwrap();
    block.commit();
    State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    )
}

fn header() -> BlockHeader {
    BlockHeader::new(std::num::NonZeroU64::new(1).unwrap(), None, None, 1000, 0)
}

#[test]
fn economic_activation_uses_the_selected_result_owner_and_declares_its_tables() {
    use iroha_data_model::runtime::definition::DefinitionDescriptorV1;

    let world = World::default();
    let module = PARLIAMENT_ECONOMICS.module;
    let original = world.view().runtime_selection().clone();
    assert!(activate_additions_for_testing(&world, module).is_err());
    assert_eq!(world.view().runtime_selection(), &original);
    activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
    let profile = world.view().runtime_selection().services_profile;
    activate_additions_for_testing(&world, module).unwrap();
    let selection = world.view().runtime_selection().clone();
    assert_eq!(selection.services_profile, profile);
    let catalog = crate::runtime::release_catalog().unwrap();
    let handler = binding(&selection, WIRE).unwrap().implementation;
    let DefinitionDescriptorV1::Implementation(owner) = &catalog.definitions[&handler] else {
        panic!("economic binding must select an implementation")
    };
    assert_eq!(owner.services_profile, profile);
    for field in PARLIAMENT_ANONYMOUS
        .storage
        .iter()
        .chain(PARLIAMENT_ECONOMICS.storage)
    {
        let storage = catalog.world_storage[field.field()];
        assert!(selection.installed_storage.contains(&storage));
        assert!(owner.reads.contains(&storage));
        assert!(owner.writes.contains(&storage));
    }
    activate_additions_for_testing(&world, module).unwrap();
    assert_eq!(world.view().runtime_selection(), &selection);
}

#[test]
fn c6_selected_handler_and_candidate_testing_still_cannot_create_economic_authority() {
    let state = fixture();
    let mut block = state.block(header());
    let mut tx = block.transaction();
    assert!(selected(tx.world.runtime_selection()));
    parliament_runtime_enactment::require_production_support(tx.world.runtime_selection()).unwrap();
    assert!(!parliament_ballot_qualified_v1());
    let mut terms = sample_mandate();
    terms.root = *tx.network_id().as_bytes();
    let mut proposal = example();
    proposal.motion.root = terms.root;
    proposal.motion.mandate = frame(&terms).unwrap();
    assert_eq!(proposal.checked_mandate().unwrap(), terms);
    let kind = ProposalKind::EconomicMandate(Box::new(proposal.clone()));
    let content = ProposalContentId::derive_v1(&kind);
    let input = ExecuteEconomicOperationV1::new(&OperationV1 {
        facility: terms.facility,
        business: terms.facility,
        mandate: terms.id().unwrap(),
        operation: anonymous_governance_attempt_id_v1(content, 0).into_bytes(),
        prior: 0,
        action: ActionV1::CreateEconomicAttempt {
            proposal: frame(&proposal).unwrap(),
            attempt_sequence: 0,
        },
    })
    .unwrap();
    let error = input.execute(&terms.manager, &mut tx).unwrap_err();
    assert!(
        error.to_string().contains("qualified binding ballot"),
        "{error}"
    );
    assert!(tx.world.parliament_anonymous_attempts.is_empty());
    assert!(tx.world.parliament_anonymous_due.is_empty());
    assert!(tx.world.economic_records.is_empty());
    assert_eq!(
        producer_finance::transaction_head(&tx.world, terms.facility),
        Ok(None)
    );
}

#[test]
fn economic_liabilities_pin_the_original_wire_until_the_last_live_index_entry() {
    let state = fixture();
    let mut block = state.block(header());
    let mut tx = block.transaction();
    let selection = tx.world.runtime_selection().clone();
    let interface = binding(&selection, WIRE).unwrap().interface;
    let mut disabled = selection.clone();
    disabled.restrictions.push(RestrictionEntryV1 {
        definition: interface,
        restriction: RestrictionV1::Disabled(3),
    });
    disabled
        .restrictions
        .sort_unstable_by_key(|entry| entry.definition);
    let mut finish = disabled.clone();
    finish
        .restrictions
        .iter_mut()
        .find(|entry| entry.definition == interface)
        .unwrap()
        .restriction = RestrictionV1::CompletionOnly(3);
    let mut unbound = selection.clone();
    unbound.bindings.retain(|entry| entry.wire_id != WIRE);
    assert!(selected(&selection));
    assert!(!selected(&disabled) && !selected(&finish) && !selected(&unbound));
    let empty = LiveObligations::of(&tx.world);
    assert!(empty.is_empty());
    let key = "live".to_owned();
    // The native census reads the same authenticated index as the servicing transaction.
    // An injected count with no book cannot pass independent restore reconciliation.
    tx.world
        .economic_records
        .insert(key.clone(), frame(&1_u64).unwrap());
    let live = LiveObligations::for_activation(&tx.world);
    assert!(live.economics && !live.is_empty());
    let published = PublishedDefinitions(&tx.world.runtime_definitions);
    assert_eq!(live, LiveObligations::of(&tx.world));
    let implementation = binding(&selection, WIRE).unwrap().implementation;
    let storage =
        crate::runtime::release_catalog().unwrap().world_storage["world.economic_records"];
    let retained = live.required_definitions(&selection, &published).unwrap();
    for id in [interface, implementation, storage, selection.kernel] {
        assert!(retained.contains(&id));
        let mut next = selection.clone();
        next.restrictions = vec![RestrictionEntryV1 {
            definition: id,
            restriction: RestrictionV1::Disabled(1),
        }];
        assert!(
            stranded(&selection, &next, &published, &live).is_some(),
            "{id}"
        );
    }
    let mut next = selection.clone();
    next.installed_storage.retain(|id| *id != storage);
    assert!(stranded(&selection, &next, &published, &live).is_some());
    assert!(live.required_definitions(&next, &published).is_err());
    assert_eq!(stranded(&selection, &next, &published, &empty), None);
    let mut rebound = selection.clone();
    rebound
        .bindings
        .iter_mut()
        .find(|b| b.wire_id == WIRE)
        .unwrap()
        .implementation = DefinitionId([0x94; 32]);
    assert!(stranded(&selection, &rebound, &published, &live).is_some());
    assert!(can_admit_with_completion(&selection, &published, WIRE));
    assert!(!can_admit_with_completion(&disabled, &published, WIRE));
    assert_eq!(stranded(&selection, &selection, &published, &live), None);
    assert_eq!(stranded(&selection, &finish, &published, &live), None);
    for successor in [&disabled, &unbound] {
        let reason = stranded(&selection, successor, &published, &live).unwrap();
        assert!(reason.contains("live economic obligations"), "{reason}");
    }
    assert!(
        producer_finance::validate_restore(
            &*tx.world,
            tx.network_id(),
            tx.block_height(),
            Some(tx.block_unix_timestamp_ms())
        )
        .is_err()
    );
    tx.world.economic_records.remove(key);
    let empty = LiveObligations::for_activation(&tx.world);
    assert!(!empty.economics);
    assert_eq!(
        stranded(
            &selection,
            &disabled,
            &PublishedDefinitions(&tx.world.runtime_definitions),
            &empty
        ),
        None
    );
    producer_finance::validate_restore(
        &*tx.world,
        tx.network_id(),
        tx.block_height(),
        Some(tx.block_unix_timestamp_ms()),
    )
    .unwrap();
}

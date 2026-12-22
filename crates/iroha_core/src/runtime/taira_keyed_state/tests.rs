//! Each certified step stays exact, bounded and exclusive to its one predecessor, and only the
//! activated fourth step gives the authorized deployment its testnet Parliament authority.

use std::collections::BTreeMap;

use iroha_crypto::{Hash, HashOf, Signature};
use iroha_data_model::{
    isi::runtime_upgrade::AttestRuntimeSupportV1,
    runtime::{
        definition::{DefinitionDescriptorV1, DefinitionId, RootSelectionV1},
        keyed_state::{adoption_kernel, profile_id},
        lifecycle::{
            ChangeSetId, ChangeSetV1, RuntimeNoticeV1, RuntimeRejectionV1, SelectionTransitionV1,
            SupportAttestationV1, committee_digest,
        },
        taira_keyed_state::{
            TAIRA_KEYED_STATE_SIGNATURE_DOMAIN_V1, TAIRA_KEYED_STATE_VERSION_V1,
            TairaKeyedStatePlanV1,
        },
    },
};

use super::*;
use crate::{
    runtime::{
        attestation::sign_support,
        ironwood, keyed_state, lifecycle_activation,
        taira_activation::{
            fixture_deployment,
            tests::{attest_all, time_ironwood_chain, with_transaction},
        },
    },
    smartcontracts::isi::{
        sorafs_bootstrap::tests::{Fixture, account},
        sorafs_provider_admission::test_fixture::key,
    },
    sumeragi::test_chain::fixture_keys,
};

#[path = "tests/rehearsal.rs"]
mod rehearsal;

/// Taira's selection since H12794, as read from its authenticated runtime route.
const LIVE_TIME_IRONWOOD_SELECTION: &str =
    "fa2c12731914ae7b6de6f7cd8440aa174db2daf8eb2bb3336af2feeffae729d3";

/// Taira's selection since its Parliament activation, as its banks authenticated it at H22356.
const LIVE_PARLIAMENT_SELECTION: &str =
    "1699284d27115267a5171f2ae2ec7b9718378c1b780a0b0d8925d192dc329a2b";

/// The selection the host profile cutover leaves from the keyed selection this release's Taira
/// lineage reaches: the keyed selection with this release's host profile in place of the
/// retired one.
const HOST_PROFILE_CUTOVER_SUCCESSOR: &str =
    "39ae412e4c8b40a167f0f8c8075c96d812f3c52295ef563733d0e818c5a18479";

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x25; 32])))
}

/// Taira's selection and everything its chain has published.
fn taira() -> (
    RootSelectionV1,
    BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    let (repaired, mut published) = ironwood::taira_repaired_chain(network()).expect("repaired");
    let applied =
        ironwood::taira_time_ironwood_change_set(network(), 100, [0x27; 32], &repaired, &published)
            .expect("exact composition")
            .apply(&repaired, &published)
            .expect("change applies");
    published.extend(applied.published);
    (applied.selection, published)
}

fn adoption_kernel_id() -> DefinitionId {
    let catalog = crate::runtime::release_catalog().expect("catalog");
    adoption_kernel(&catalog.keyed_storage)
        .id()
        .expect("adoption kernel")
}

#[test]
fn this_release_reconstructs_the_selection_taira_runs() {
    let (selection, _) = taira();
    assert_eq!(
        hex::encode(selection.id().expect("selection id").0),
        LIVE_TIME_IRONWOOD_SELECTION,
    );
    assert_eq!(
        ironwood::taira_time_ironwood_selection(network()).expect("selection"),
        selection,
        "the selection does not depend on the activation's height or qualification",
    );
}

#[test]
fn the_two_steps_are_the_exact_kernel_adoption_then_the_exact_profile_cutover() {
    let catalog = crate::runtime::release_catalog().expect("catalog");
    let (selection, mut published) = taira();
    assert_ne!(selection.kernel, catalog.baseline.kernel);
    assert!(
        catalog
            .keyed_storage
            .iter()
            .all(|id| selection.installed_storage.binary_search(id).is_err()),
        "Taira installs no State-level owner yet",
    );

    let (step, adoption) =
        keyed_state::taira_next_change_set(network(), &selection, &published, 100, [0x61; 32])
            .expect("kernel adoption");
    assert_eq!(step, KeyedStateStep::KernelAdoption);
    assert_eq!(
        adoption.transitions,
        [SelectionTransitionV1::SetKernel(adoption_kernel_id())],
    );
    assert_eq!(
        adoption.publish,
        [adoption_kernel(&catalog.keyed_storage)],
        "the adoption publishes the catalog's kernel and nothing else",
    );
    assert_eq!(adoption.predecessor, selection.id().unwrap());
    let applied = adoption.apply(&selection, &published).expect("applies");
    keyed_state::validate_transition(&selection, &applied.selection).expect("supported");
    let adopted = applied.selection;
    let mut expected = selection.clone();
    expected.kernel = adoption_kernel_id();
    assert_eq!(adopted, expected, "the adoption changes the kernel alone");
    assert_eq!(catalog.unsupported(&adopted), None);
    published.extend(applied.published);

    let (step, cutover) =
        keyed_state::taira_next_change_set(network(), &adopted, &published, 200, [0x62; 32])
            .expect("profile cutover");
    assert_eq!(step, KeyedStateStep::ProfileCutover);
    let permission = crate::runtime::state_row_permission::descriptor()
        .id()
        .unwrap();
    let mut transitions: Vec<_> = catalog
        .keyed_storage
        .iter()
        .copied()
        .map(SelectionTransitionV1::InstallStorage)
        .collect();
    transitions.push(SelectionTransitionV1::SetCommitmentProfile(profile_id()));
    transitions.push(SelectionTransitionV1::Activate(permission));
    assert_eq!(cutover.transitions, transitions);
    assert_eq!(cutover.predecessor, adoption.successor);
    let applied = cutover.apply(&adopted, &published).expect("applies");
    keyed_state::validate_transition(&adopted, &applied.selection).expect("supported");
    let keyed = applied.selection;
    assert!(keyed_state::selected(&keyed));
    assert_eq!(keyed.kernel, adopted.kernel);
    assert_eq!(keyed.services_profile, selection.services_profile);
    assert_eq!(keyed.bindings, selection.bindings);
    assert_eq!(catalog.unsupported(&keyed), None);
    keyed_state::schema_digest(&keyed).expect("this release resolves the keyed schema");
    published.extend(applied.published);
    keyed.check_closure(&published).expect("closed successor");

    // Taira's original release founded it on its own host profile, which this release retains
    // without executing: the keyed selection still selects it.
    let retired = crate::runtime::retired_host_profile::ID;
    let own = crate::runtime::retired_host_profile::executable(catalog).expect("own profile");
    assert!(crate::runtime::retired_host_profile::selected(&keyed));
    assert!(!keyed.active.contains(&own));
    assert_eq!(
        crate::runtime::attestation::active_host_profiles(&keyed, &published),
        [retired]
    );

    // On another host profile this release does not found roots with, the Parliament activation
    // is refused even though the release compiles that profile.
    let founded =
        crate::runtime::attestation::active_host_profiles(&catalog.baseline, &catalog.definitions);
    assert_eq!(founded, [own]);
    let other = crate::runtime::attestation::release_host_profiles(catalog)
        .into_iter()
        .find(|id| !founded.contains(id) && *id != retired)
        .expect("the release compiles another host profile");
    let mut retained = keyed.clone();
    retained.active.retain(|id| *id != retired);
    retained.active.push(other);
    retained.active.sort_unstable();
    let mut with_other = published.clone();
    with_other.insert(other, catalog.definitions[&other].clone());
    assert_eq!(catalog.unsupported(&retained), None);
    let refused =
        keyed_state::taira_next_change_set(network(), &retained, &with_other, 300, [0x63; 32])
            .expect_err("the activation waits for the ABI cutover");
    assert!(
        refused.contains("host profile this release executes"),
        "{refused}"
    );

    // The keyed selection of the retired profile takes the third step, the host profile cutover,
    // and nothing but that step: no Parliament activation is drafted from it.
    assert!(keyed_state::next_change_set(network(), &keyed, &published, 300, [0x63; 32]).is_err());
    let (step, host_cutover) =
        keyed_state::taira_next_change_set(network(), &keyed, &published, 300, [0x63; 32])
            .expect("host profile cutover");
    assert_eq!(step, KeyedStateStep::HostProfileCutover);
    assert_eq!(host_cutover.predecessor, cutover.successor);
    assert_eq!(
        host_cutover.publish,
        [catalog.definitions[&own].clone()],
        "the cutover publishes this release's host profile and nothing else",
    );
    assert_eq!(
        host_cutover.transitions,
        [
            SelectionTransitionV1::Activate(own),
            SelectionTransitionV1::Restrict {
                definition: retired,
                restriction: iroha_data_model::runtime::lifecycle::RestrictionKindV1::Disabled,
            },
            SelectionTransitionV1::Deactivate(retired),
        ],
    );
    let applied = host_cutover.apply(&keyed, &published).expect("applies");
    keyed_state::validate_transition(&keyed, &applied.selection).expect("supported");
    let executed = applied.selection;
    let mut expected = keyed.clone();
    expected.active.retain(|id| *id != retired);
    expected.active.push(own);
    expected.active.sort_unstable();
    assert_eq!(
        executed, expected,
        "the cutover swaps the host profile alone"
    );
    assert_eq!(
        hex::encode(executed.id().expect("successor id").0),
        HOST_PROFILE_CUTOVER_SUCCESSOR,
        "the exact successor of Taira's keyed selection",
    );
    assert!(!crate::runtime::retired_host_profile::selected(&executed));
    assert_eq!(catalog.unsupported(&executed), None);
    // The retired profile executes nothing, so a live escrow that may invoke contracts needs only
    // the profile this release executes; a kernel change still strands it.
    let escrow = crate::runtime::obligations::LiveObligations::with_escrows(1);
    assert_eq!(
        crate::runtime::obligations::stranded(&keyed, &executed, &published, &escrow),
        None
    );
    assert!(
        crate::runtime::obligations::stranded(&selection, &adopted, &published, &escrow).is_some()
    );
    published.extend(applied.published);
    executed
        .check_closure(&published)
        .expect("closed successor");
    assert_eq!(
        crate::runtime::attestation::active_host_profiles(&executed, &published),
        founded
    );
    // No second host profile cutover: the successor no longer selects the retired profile.
    assert!(
        keyed_state::host_profile_cutover(network(), &executed, &published, 400, [0x64; 32])
            .is_err()
    );

    // The executed keyed selection takes the fourth step, the anonymous Parliament activation,
    // composed with the native bundle it binds.
    assert!(
        keyed_state::next_change_set(network(), &executed, &published, 400, [0x64; 32]).is_err()
    );
    let (step, activation) =
        keyed_state::taira_next_change_set(network(), &executed, &published, 400, [0x64; 32])
            .expect("Parliament activation");
    assert_eq!(step, KeyedStateStep::ParliamentActivation);
    assert_eq!(activation.predecessor, host_cutover.successor);
    assert!(
        activation.transitions.iter().all(|transition| !matches!(
            transition,
            SelectionTransitionV1::SetKernel(_) | SelectionTransitionV1::SetCommitmentProfile(_)
        )),
        "the activation changes neither the kernel nor the commitment profile",
    );
    let keyed = executed;
    let applied = activation.apply(&keyed, &published).expect("applies");
    let parliament = applied.selection;
    assert!(crate::runtime::parliament_anonymous_installed(&parliament).unwrap());
    assert!(!crate::runtime::parliament_anonymous_installed(&keyed).unwrap());
    assert!(keyed_state::selected(&parliament));
    assert_eq!(parliament.kernel, keyed.kernel);
    assert_eq!(catalog.unsupported(&parliament), None);
    published.extend(applied.published);
    parliament
        .check_closure(&published)
        .expect("closed successor");
    assert_eq!(
        hex::encode(parliament.id().expect("selection id").0),
        LIVE_PARLIAMENT_SELECTION,
        "this release reconstructs the selection Taira runs now",
    );

    // The selection with the family installed takes the last step, the restoration of the original
    // host profile beside this release's own, and nothing follows it.
    use crate::runtime::retired_host_profile::{restored, selected as original_selected};
    let (step, restoration) =
        keyed_state::taira_next_change_set(network(), &parliament, &published, 500, [0x65; 32])
            .expect("restoration");
    assert_eq!(step, KeyedStateStep::BaselineHostProfileRestoration);
    assert_eq!(restoration.predecessor, activation.successor);
    assert_eq!(
        restoration.transitions,
        [SelectionTransitionV1::Activate(retired)]
    );
    assert!(
        restoration.publish.is_empty(),
        "Taira published it at genesis"
    );
    let dual = restoration
        .apply(&parliament, &published)
        .expect("applies")
        .selection;
    let mut expected = parliament.clone();
    expected.active.push(retired);
    expected.active.sort_unstable();
    assert_eq!(dual, expected, "the step adds the original profile alone");
    assert!(restored(&dual) && !restored(&parliament) && !original_selected(&parliament));
    assert_eq!(catalog.unsupported(&dual), None);
    dual.check_closure(&published).expect("closed successor");
    keyed_state::validate_transition(&parliament, &dual).expect("supported");
    assert_eq!(
        crate::runtime::obligations::stranded(&parliament, &dual, &published, &escrow),
        None
    );
    assert!(
        keyed_state::taira_next_change_set(network(), &dual, &published, 600, [0x66; 32]).is_err(),
        "no certified step follows the restoration"
    );

    // No other selection takes it: none of the earlier ones, not the restoration's own successor,
    // and not the family on any other set of host profiles.
    let mut other_profile = parliament.clone();
    other_profile.active.retain(|id| *id != own);
    other_profile.active.push(other);
    other_profile.active.sort_unstable();
    let mut wider_profile = parliament.clone();
    wider_profile.active.push(other);
    wider_profile.active.sort_unstable();
    let mut original_alone = parliament.clone();
    original_alone.active.retain(|id| *id != own);
    original_alone.active.push(retired);
    original_alone.active.sort_unstable();
    let mut with_other = published.clone();
    with_other.insert(other, catalog.definitions[&other].clone());
    for (name, previous) in [
        ("Time and Ironwood", &selection),
        ("kernel adoption", &adopted),
        ("keyed", &keyed),
        ("already restored", &dual),
        ("another host profile", &other_profile),
        ("a further host profile", &wider_profile),
        ("the original profile alone", &original_alone),
    ] {
        assert!(
            keyed_state::baseline_host_profile_restoration(
                network(),
                previous,
                &with_other,
                600,
                [0x66; 32],
            )
            .is_err(),
            "{name}"
        );
        let next =
            keyed_state::taira_next_change_set(network(), previous, &with_other, 600, [0x66; 32]);
        assert!(
            !matches!(
                next,
                Ok((KeyedStateStep::BaselineHostProfileRestoration, _))
            ),
            "{name}"
        );
    }
    // A height or qualification is required, as for every step.
    for (height, qualification) in [(1, [0x66; 32]), (600, [0; 32])] {
        assert!(
            keyed_state::taira_next_change_set(
                network(),
                &parliament,
                &published,
                height,
                qualification
            )
            .is_err()
        );
    }
}

#[test]
fn only_the_two_exact_selections_are_predecessors() {
    let catalog = crate::runtime::release_catalog().expect("catalog");
    let (selection, published) = taira();
    let (repaired, _) = ironwood::taira_repaired_chain(network()).expect("repaired");
    let extension = catalog.ironwood.as_ref().expect("Ironwood");
    // Every other selection this release compiles, the repair kernel before the activation
    // included, is refused by the Taira rule.
    for other in [
        &catalog.baseline,
        &extension.selection,
        &catalog.lifecycle,
        &repaired,
    ] {
        assert!(
            keyed_state::taira_next_change_set(network(), other, &published, 100, [0x61; 32])
                .is_err()
        );
    }
    // The general drafter still refuses a kernel it does not know as an adoption predecessor.
    assert!(
        keyed_state::next_change_set(network(), &repaired, &published, 100, [0x61; 32])
            .expect_err("the repaired selection is not Taira's")
            .contains("cannot import the keyed State owners"),
    );
    // One changed definition is another selection.
    let mut restricted = selection.clone();
    restricted
        .restrictions
        .push(iroha_data_model::runtime::definition::RestrictionEntryV1 {
            definition: selection.active[0],
            restriction: iroha_data_model::runtime::definition::RestrictionV1::AdmissionClosed(2),
        });
    assert!(
        keyed_state::taira_next_change_set(network(), &restricted, &published, 100, [0x61; 32])
            .is_err()
    );
    assert!(
        keyed_state::next_change_set(network(), &restricted, &published, 100, [0x61; 32]).is_err()
    );
    // The baseline route is unchanged.
    let baseline: BTreeMap<_, _> = catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect();
    let first = keyed_state::next_change_set(network(), &catalog.baseline, &baseline, 10, [1; 32])
        .expect("baseline adoption");
    assert_eq!(
        first.transitions,
        [SelectionTransitionV1::SetKernel(adoption_kernel_id())],
    );
}

fn plan(fixture: &Fixture, ahead: u64) -> TairaKeyedStatePlanV1 {
    let height = fixture.chain.height() + ahead;
    let view = fixture.chain.state().view();
    let (_, change_set) = keyed_state::taira_next_change_set(
        fixture.chain.network_id(),
        view.world().runtime_selection(),
        &PublishedDefinitions(view.world().runtime_definitions()),
        height,
        [0x42; 32],
    )
    .expect("exact step");
    TairaKeyedStatePlanV1 {
        version: TAIRA_KEYED_STATE_VERSION_V1,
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
        authorization_digest: [0x46; 32],
        release_digest: [0x44; 32],
        source_closure_digest: [0x45; 32],
    }
}

fn sign(plan: TairaKeyedStatePlanV1) -> TairaKeyedStateCertificateV1 {
    let frame = norito::encode_canonical(&plan).expect("plan frame");
    let bytes = [TAIRA_KEYED_STATE_SIGNATURE_DOMAIN_V1, frame.as_slice()].concat();
    let signatures = std::array::from_fn(|index| {
        let signer = fixture_keys()
            .into_iter()
            .find(|key| key.public_key() == &plan.committee[index])
            .expect("fixture validator");
        Signature::new(signer.private_key(), &bytes)
    });
    TairaKeyedStateCertificateV1 { plan, signatures }
}

fn validate(
    fixture: &Fixture,
    certificate: &TairaKeyedStateCertificateV1,
) -> Result<(KeyedStateStep, [u8; 32]), ValidationFail> {
    let view = fixture.chain.state().view();
    let height = fixture.chain.height() + 1;
    let committee: Vec<_> = crate::state::threshold_key_lifecycle_roster_v1(view.world(), height)
        .expect("roster")
        .iter()
        .map(|peer| peer.public_key().clone())
        .collect();
    validate_fixture_boundary(
        certificate,
        view.world(),
        &view.chain_id,
        fixture.chain.network_id(),
        height,
        1,
        &committee,
    )
}

/// Execute the handler the way the signed boundary does after it validated the certificate.
fn schedule(
    fixture: &mut Fixture,
    certificate: TairaKeyedStateCertificateV1,
) -> Result<(), InstructionExecutionError> {
    let admitted = validate(fixture, &certificate).expect("valid boundary");
    with_transaction(fixture, |tx| {
        tx.taira_keyed_state_entrypoint = Some(admitted);
        (ScheduleTairaKeyedStateV1 { certificate }).execute(&account(6), tx)
    })
}

fn advance_to(fixture: &mut Fixture, height: u64) {
    while fixture.chain.height() < height {
        let time = fixture.next_time_ms();
        fixture.chain.commit_at(time, Vec::new());
    }
}

fn status(fixture: &Fixture, change: &ChangeSetV1) -> ChangeSetStatusV1 {
    fixture
        .chain
        .state()
        .view()
        .world()
        .runtime_change_sets()
        .get(&change.id().unwrap())
        .expect("recorded")
        .status
}

fn selected(fixture: &Fixture) -> RootSelectionV1 {
    fixture
        .chain
        .state()
        .view()
        .world()
        .runtime_selection()
        .clone()
}

/// Schedule the step the chain stands at, attest it with all four validators and reach its height.
fn take_step(fixture: &mut Fixture) -> TairaKeyedStateCertificateV1 {
    let certificate = sign(plan(fixture, 5));
    schedule(fixture, certificate.clone()).expect("scheduled");
    attest_all(fixture, &certificate.plan.change_set);
    advance_to(fixture, certificate.plan.change_set.effective_height);
    certificate
}

#[test]
fn the_fixture_stands_where_taira_stands() {
    let fixture = time_ironwood_chain();
    assert_eq!(
        selected(&fixture).id().unwrap().to_string(),
        LIVE_TIME_IRONWOOD_SELECTION,
    );
}

#[test]
fn the_boundary_refuses_every_changed_context() {
    let fixture = time_ironwood_chain();
    let good = plan(&fixture, 5);
    assert_eq!(
        validate(&fixture, &sign(good.clone()))
            .expect("the exact plan is valid")
            .0,
        KeyedStateStep::KernelAdoption,
    );
    let refused = |plan: TairaKeyedStatePlanV1| {
        assert!(validate(&fixture, &sign(plan)).is_err());
    };
    refused(TairaKeyedStatePlanV1 {
        chain_id: ChainId::from("another-chain"),
        ..good.clone()
    });
    refused(TairaKeyedStatePlanV1 {
        network_id: network(),
        ..good.clone()
    });
    refused(TairaKeyedStatePlanV1 {
        expires_at_unix_ms: 0,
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
    // Another predecessor, successor, kernel or an additional transition is another change set.
    let mut predecessor = good.clone();
    predecessor.change_set.predecessor.0[0] ^= 1;
    refused(predecessor);
    let mut successor = good.clone();
    successor.change_set.successor.0[0] ^= 1;
    refused(successor);
    let mut kernel = good.clone();
    kernel.change_set.transitions = vec![SelectionTransitionV1::SetKernel(
        crate::runtime::release_catalog().unwrap().baseline.kernel,
    )];
    refused(kernel);
    let mut wider = good.clone();
    wider
        .change_set
        .transitions
        .push(SelectionTransitionV1::SetCommitmentProfile(profile_id()));
    refused(wider);
    let mut qualified = good.clone();
    qualified.change_set.qualification = [0x99; 32];
    assert!(
        validate(&fixture, &sign(qualified)).is_ok(),
        "qualification is the plan's own evidence commitment",
    );
    // A signature by anyone but the roster seat is no certificate.
    let mut forged = sign(good);
    forged.signatures.swap(0, 1);
    assert!(validate(&fixture, &forged).is_err());
}

#[test]
fn the_deployment_check_refuses_every_other_network() {
    use crate::runtime::sorafs_repair::{TAIRA_CHAIN, TAIRA_NETWORK};
    let fixture = time_ironwood_chain();
    let certificate = sign(plan(&fixture, 5));
    let view = fixture.chain.state().view();
    let height = fixture.chain.height() + 1;
    let committee = certificate.plan.committee.to_vec();
    let synthetic = ChainId::from("a-synthetic-chain");
    let taira_chain = ChainId::from(TAIRA_CHAIN);
    let taira_network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::prehashed(TAIRA_NETWORK),
    ));
    assert_eq!(taira_network.as_bytes(), &TAIRA_NETWORK);
    // Taira is the pair: its chain label on another genesis, or its genesis under another label,
    // is another network.
    for (chain_id, network) in [
        (&synthetic, fixture.chain.network_id()),
        (&taira_chain, fixture.chain.network_id()),
        (&synthetic, taira_network),
    ] {
        let error = validate_boundary(
            &certificate,
            view.world(),
            chain_id,
            network,
            height,
            1,
            &committee,
        )
        .expect_err("not Taira");
        assert!(format!("{error:?}").contains("exact Taira network"));
    }
}

#[test]
fn the_handler_refuses_without_the_certified_boundary() {
    let mut fixture = time_ironwood_chain();
    let certificate = sign(plan(&fixture, 5));
    let other = sign(TairaKeyedStatePlanV1 {
        operation_id: [0x99; 32],
        ..certificate.plan.clone()
    });
    let admitted = validate(&fixture, &other).expect("another valid plan");
    for marker in [None, Some(admitted)] {
        let certificate = certificate.clone();
        let result = with_transaction(&mut fixture, |tx| {
            tx.taira_keyed_state_entrypoint = marker;
            (ScheduleTairaKeyedStateV1 { certificate }).execute(&account(6), tx)
        });
        assert!(result.is_err());
    }
    let view = fixture.chain.state().view();
    assert!(
        view.world()
            .runtime_change_sets()
            .iter()
            .all(|(_, record)| record.change_set != certificate.plan.change_set),
    );
    for step in STEPS {
        assert!(retained_certificate(view.world(), step).unwrap().is_none());
    }
}

#[test]
fn the_five_certified_steps_activate_in_order_and_a_spent_certificate_is_refused() {
    let mut fixture = time_ironwood_chain();
    let network = fixture.chain.network_id();
    let predecessor = selected(&fixture);

    // The kernel adoption: scheduling selects nothing, and the step cannot be scheduled twice.
    let adoption = sign(plan(&fixture, 5));
    let adoption_change = adoption.plan.change_set.clone();
    schedule(&mut fixture, adoption.clone()).expect("scheduled");
    assert_eq!(selected(&fixture), predecessor);
    assert_eq!(
        status(&fixture, &adoption_change),
        ChangeSetStatusV1::Scheduled
    );
    let replayed = validate(&fixture, &adoption).expect_err("a scheduled step");
    assert!(format!("{replayed:?}").contains("already scheduled"));
    let competing = validate(&fixture, &sign(plan(&fixture, 9))).expect_err("a scheduled step");
    assert!(format!("{competing:?}").contains("already scheduled"));

    attest_all(&mut fixture, &adoption_change);
    advance_to(&mut fixture, adoption_change.effective_height);
    assert_eq!(
        status(&fixture, &adoption_change),
        ChangeSetStatusV1::Activated(adoption_change.effective_height),
    );
    let adopted = selected(&fixture);
    assert_eq!(adopted.id().unwrap(), adoption_change.successor);
    assert_eq!(adopted.kernel, adoption_kernel_id());
    assert!(!keyed_state::selected(&adopted));
    fixture
        .chain
        .state()
        .verify_world_state_accumulator()
        .expect("the adoption keeps the World commitment");

    // Its spent certificate, with any height, is no longer the step the selection takes.
    assert!(validate(&fixture, &adoption).is_err());
    let mut again = adoption.plan.clone();
    again.change_set.effective_height = fixture.chain.height() + 5;
    assert!(validate(&fixture, &sign(again)).is_err());

    // The profile cutover, from exactly the adoption's successor.
    let cutover = sign(plan(&fixture, 5));
    let cutover_change = cutover.plan.change_set.clone();
    assert_eq!(cutover_change.predecessor, adoption_change.successor);
    assert_eq!(
        validate(&fixture, &cutover).expect("the next step").0,
        KeyedStateStep::ProfileCutover,
    );
    schedule(&mut fixture, cutover.clone()).expect("scheduled");
    assert_eq!(selected(&fixture), adopted);
    assert!(validate(&fixture, &cutover).is_err());
    attest_all(&mut fixture, &cutover_change);
    advance_to(&mut fixture, cutover_change.effective_height);
    assert_eq!(
        status(&fixture, &cutover_change),
        ChangeSetStatusV1::Activated(cutover_change.effective_height),
    );
    let keyed = selected(&fixture);
    assert_eq!(keyed.id().unwrap(), cutover_change.successor);
    assert!(keyed_state::selected(&keyed));
    assert!(crate::runtime::state_row_permission::active(&keyed));

    // Both receipts stay, and the lineage reads back through both steps and the repair.
    {
        let view = fixture.chain.state().view();
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::KernelAdoption)
                .unwrap()
                .as_ref(),
            Some(&adoption),
        );
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::ProfileCutover)
                .unwrap()
                .as_ref(),
            Some(&cutover),
        );
        let policy =
            lifecycle_activation::committed_policy(view.world(), network, fixture.chain.height())
                .expect("complete lineage through both steps");
        assert!(policy.active);
        assert_eq!(policy.selection, cutover_change.successor);
    }

    // The keyed chain keeps executing, and its published State reproduces from a cold capture.
    let applied = fixture
        .chain
        .state()
        .verify_replayed_state_commitment()
        .expect("keyed State reproduces");
    let time = fixture.next_time_ms();
    fixture.chain.commit_at(time, Vec::new());
    assert_eq!(
        fixture
            .chain
            .committed(fixture.chain.height())
            .commitment()
            .execution
            .parent_world_state_root,
        applied,
    );

    // Neither spent certificate is the next step. Until the fourth step activates, this network
    // has no testnet Parliament authority, even when it is the authorized deployment.
    for spent in [&adoption, &cutover] {
        assert!(validate(&fixture, spent).is_err());
        let mut later = spent.plan.clone();
        later.change_set.effective_height = fixture.chain.height() + 5;
        assert!(validate(&fixture, &sign(later)).is_err());
    }
    let chain_id = fixture.chain.state().view().chain_id.clone();
    let authority = |fixture: &Fixture| {
        let view = fixture.chain.state().view();
        taira_testnet_parliament_authority(view.world(), &chain_id, network)
            .expect("readable authority")
    };
    fixture_deployment::allow(&chain_id, network);
    assert_eq!(authority(&fixture), None);

    // The third step moves the keyed selection off Taira's retired host profile, under which
    // this release executes no VM code. The Parliament activation is no step of it.
    assert!(crate::runtime::retired_host_profile::selected(&keyed));
    let host = sign(plan(&fixture, 5));
    let host_change = host.plan.change_set.clone();
    assert_eq!(host_change.predecessor, cutover_change.successor);
    assert_eq!(
        validate(&fixture, &host).expect("the third step").0,
        KeyedStateStep::HostProfileCutover,
    );
    // The State is keyed now: the step goes through ordinary signed transactions, as on Taira.
    let (time, signed) = schedule_transaction(&mut fixture, host.clone());
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);
    assert_eq!(selected(&fixture), keyed);
    assert!(validate(&fixture, &host).is_err());
    assert_eq!(
        attest_by_transactions(&mut fixture, &host_change),
        [true, true, true, true],
    );
    advance_to(&mut fixture, host_change.effective_height);
    assert_eq!(
        status(&fixture, &host_change),
        ChangeSetStatusV1::Activated(host_change.effective_height),
    );
    let executed = selected(&fixture);
    assert_eq!(executed.id().unwrap(), host_change.successor);
    assert!(!crate::runtime::retired_host_profile::selected(&executed));
    assert!(keyed_state::selected(&executed));
    assert_eq!(authority(&fixture), None, "the cutover grants nothing");
    {
        let view = fixture.chain.state().view();
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::HostProfileCutover)
                .unwrap()
                .as_ref(),
            Some(&host),
        );
        assert!(
            !crate::smartcontracts::ivm::retired_host_profile_selected(view.world()),
            "VM code is admitted again, under the profile this release executes",
        );
    }
    // No spent certificate, nor a second host profile cutover, is the next step.
    for spent in [&adoption, &cutover, &host] {
        assert!(validate(&fixture, spent).is_err());
        let mut later = spent.plan.clone();
        later.change_set.effective_height = fixture.chain.height() + 5;
        assert!(validate(&fixture, &sign(later)).is_err());
    }

    // The fourth step activates the anonymous Parliament family on the executed keyed selection.
    let activation = sign(plan(&fixture, 5));
    let activation_change = activation.plan.change_set.clone();
    assert_eq!(activation_change.predecessor, host_change.successor);
    assert_eq!(
        validate(&fixture, &activation).expect("the fourth step").0,
        KeyedStateStep::ParliamentActivation,
    );
    let (time, signed) = schedule_transaction(&mut fixture, activation.clone());
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);
    assert_eq!(authority(&fixture), None, "scheduling grants nothing");
    assert_eq!(
        attest_by_transactions(&mut fixture, &activation_change),
        [true, true, true, true],
    );
    advance_to(&mut fixture, activation_change.effective_height);
    assert_eq!(
        status(&fixture, &activation_change),
        ChangeSetStatusV1::Activated(activation_change.effective_height),
    );
    let parliament = selected(&fixture);
    assert!(crate::runtime::parliament_anonymous_installed(&parliament).unwrap());
    assert!(keyed_state::selected(&parliament));
    assert_eq!(
        authority(&fixture),
        Some(
            iroha_data_model::governance::anonymous_ballot::TairaTestnetBallotAuthorityV1 {
                profile:
                    iroha_data_model::governance::anonymous_ballot::TAIRA_TESTNET_BALLOT_PROFILE_V1,
                activation_plan: activation.plan.id().unwrap(),
                owner_authorization: activation.plan.authorization_digest,
            }
        ),
    );
    {
        let view = fixture.chain.state().view();
        assert!(
            crate::smartcontracts::isi::sccp::parliament_iface::parliament_binding_ballot_available(
                view.world(),
                &chain_id,
                network,
            )
        );
        // Another deployment with the same State has no authority: the strict rule.
        let other = ChainId::from("not-taira");
        assert_eq!(
            taira_testnet_parliament_authority(view.world(), &other, network).unwrap(),
            None
        );
        assert!(
            !crate::smartcontracts::isi::sccp::parliament_iface::parliament_binding_ballot_available(
                view.world(),
                &other,
                network,
            )
        );
    }

    // Of the spent certificates none is the step that follows, whatever its height.
    for spent in [&adoption, &cutover, &host, &activation] {
        assert!(validate(&fixture, spent).is_err());
        let mut later = spent.plan.clone();
        later.change_set.effective_height = fixture.chain.height() + 5;
        assert!(validate(&fixture, &sign(later)).is_err());
    }
    {
        let view = fixture.chain.state().view();
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::ParliamentActivation)
                .unwrap()
                .as_ref(),
            Some(&activation),
        );
    }
    the_restoration_takes_its_own_certificate_and_refuses_every_other_one(
        &mut fixture,
        [adoption, cutover, host, activation],
    );
}

/// The last step, from the chain that took the four before it: it needs its own certificate, signed
/// by all four seats, and all four attestations, and nothing less schedules or activates it.
fn the_restoration_takes_its_own_certificate_and_refuses_every_other_one(
    fixture: &mut Fixture,
    spent: [TairaKeyedStateCertificateV1; 4],
) {
    use crate::{
        runtime::retired_host_profile,
        smartcontracts::ivm::{artifact_profile, baseline_host_profile_restored},
    };
    let network = fixture.chain.network_id();
    let chain_id = fixture.chain.state().view().chain_id.clone();
    let parliament = selected(fixture);
    let authority = {
        let view = fixture.chain.state().view();
        taira_testnet_parliament_authority(view.world(), &chain_id, network).unwrap()
    };
    assert!(authority.is_some());
    let baseline_artifact =
        crate::smartcontracts::ivm::profile::tests::contract(ivm::IvmProfileId::BASELINE_ABI_V1);
    let runs_baseline = |fixture: &Fixture| {
        let view = fixture.chain.state().view();
        let restored = baseline_host_profile_restored(view.world());
        assert_eq!(
            artifact_profile(view.world(), &baseline_artifact).engine() == ivm::IvmEngine::Baseline,
            restored,
        );
        assert!(
            !crate::smartcontracts::ivm::retired_host_profile_selected(view.world()),
            "this release's own contracts are admitted throughout",
        );
        restored
    };
    assert!(!runs_baseline(fixture));

    let good = plan(fixture, 5);
    assert_eq!(
        validate(fixture, &sign(good.clone()))
            .expect("the exact plan")
            .0,
        KeyedStateStep::BaselineHostProfileRestoration,
    );
    assert_eq!(good.change_set.predecessor, parliament.id().unwrap());

    // Under-signed: every seat's own signature is needed. One seat short, another seat's or a
    // stranger's signature, or a signature over another plan is no certificate.
    let certificate = sign(good.clone());
    let elsewhere = sign(TairaKeyedStatePlanV1 {
        operation_id: [0x99; 32],
        ..good.clone()
    });
    let stranger = iroha_crypto::KeyPair::from_seed(vec![0xE7; 32], good.committee[0].algorithm());
    let frame = norito::encode_canonical(&good).expect("plan frame");
    let message = [TAIRA_KEYED_STATE_SIGNATURE_DOMAIN_V1, frame.as_slice()].concat();
    for seat in 0..4 {
        for signature in [
            certificate.signatures[(seat + 1) % 4].clone(),
            elsewhere.signatures[seat].clone(),
            Signature::new(stranger.private_key(), &message),
            // The right key without the domain separator.
            Signature::new(
                fixture_keys()
                    .into_iter()
                    .find(|key| key.public_key() == &good.committee[seat])
                    .expect("fixture validator")
                    .private_key(),
                &frame,
            ),
        ] {
            let mut forged = certificate.clone();
            forged.signatures[seat] = signature;
            assert!(validate(fixture, &forged).is_err(), "seat {seat}");
        }
    }
    // Nor does a committee that is not the scheduled one, even when all of it signed.
    let mut foreign = good.clone();
    foreign.committee[3] = stranger.public_key().clone();
    let foreign_message = foreign.signing_bytes().expect("canonical plan");
    let foreign = TairaKeyedStateCertificateV1 {
        signatures: std::array::from_fn(|index| {
            let signer = fixture_keys()
                .into_iter()
                .find(|key| key.public_key() == &foreign.committee[index])
                .unwrap_or_else(|| stranger.clone());
            Signature::new(signer.private_key(), &foreign_message)
        }),
        plan: foreign,
    };
    foreign
        .verify()
        .expect("four valid signatures of another committee");
    assert!(validate(fixture, &foreign).is_err());

    // Malformed: any other context, change set or missing commitment, signed by all four seats.
    let own = retired_host_profile::executable(crate::runtime::release_catalog().unwrap()).unwrap();
    let original = retired_host_profile::ID;
    let changed: Vec<(&str, Box<dyn Fn(&mut TairaKeyedStatePlanV1)>)> = vec![
        ("version", Box::new(|plan| plan.version += 1)),
        (
            "chain",
            Box::new(|plan| plan.chain_id = ChainId::from("another-chain")),
        ),
        (
            "network",
            Box::new(|plan| plan.network_id = self::network()),
        ),
        ("operation", Box::new(|plan| plan.operation_id = [0; 32])),
        (
            "owner authorization",
            Box::new(|plan| plan.authorization_digest = [0; 32]),
        ),
        ("release", Box::new(|plan| plan.release_digest = [0; 32])),
        (
            "source closure",
            Box::new(|plan| plan.source_closure_digest = [0; 32]),
        ),
        (
            "qualification",
            Box::new(|plan| plan.change_set.qualification = [0; 32]),
        ),
        ("expiry", Box::new(|plan| plan.expires_at_unix_ms = 0)),
        ("roster order", Box::new(|plan| plan.committee.swap(0, 1))),
        ("no notice", Box::new(|plan| plan.notice.blocks = 0)),
        ("short notice", Box::new(|plan| plan.notice.blocks = 100)),
        (
            "past height",
            Box::new(|plan| plan.change_set.effective_height = 2),
        ),
        (
            "predecessor",
            Box::new(|plan| plan.change_set.predecessor.0[0] ^= 1),
        ),
        (
            "successor",
            Box::new(|plan| plan.change_set.successor.0[0] ^= 1),
        ),
        (
            "published definition",
            Box::new(|plan| {
                plan.change_set
                    .publish
                    .push(retired_host_profile::descriptor())
            }),
        ),
        (
            "no transition",
            Box::new(|plan| plan.change_set.transitions.clear()),
        ),
        (
            "another definition",
            Box::new(move |plan| {
                plan.change_set.transitions = vec![SelectionTransitionV1::Activate(own)];
            }),
        ),
        (
            "the original profile alone",
            Box::new(move |plan| {
                plan.change_set
                    .transitions
                    .push(SelectionTransitionV1::Deactivate(own));
            }),
        ),
        (
            "a restriction",
            Box::new(move |plan| {
                plan.change_set
                    .transitions
                    .push(SelectionTransitionV1::Restrict {
                        definition: original,
                        restriction:
                            iroha_data_model::runtime::lifecycle::RestrictionKindV1::Disabled,
                    });
            }),
        ),
    ];
    for (name, change) in &changed {
        let mut plan = good.clone();
        change(&mut plan);
        assert!(validate(fixture, &sign(plan)).is_err(), "{name}");
    }

    // Replayed: no earlier step's certificate schedules this one, through the real boundary.
    for certificate in &spent {
        let (time, signed) = schedule_transaction(fixture, certificate.clone());
        assert!(!queue_admits(&fixture.chain.state().view(), &signed));
        assert_eq!(fixture.chain.commit_at(time, vec![signed]), [false]);
    }
    let mut unsigned = sign(plan(fixture, 5));
    unsigned.signatures.swap(2, 3);
    let (time, signed) = schedule_transaction(fixture, unsigned);
    assert!(!queue_admits(&fixture.chain.state().view(), &signed));
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [false]);
    assert_eq!(selected(fixture), parliament);

    // Scheduled but attested by three of the four validators, it lapses and selects nothing.
    let first = sign(plan(fixture, 6));
    let first_change = first.plan.change_set.clone();
    let (time, signed) = schedule_transaction(fixture, first.clone());
    assert!(queue_admits(&fixture.chain.state().view(), &signed));
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);
    assert_eq!(status(fixture, &first_change), ChangeSetStatusV1::Scheduled);
    assert_eq!(selected(fixture), parliament, "scheduling selects nothing");
    assert!(!runs_baseline(fixture));
    for again in [first.clone(), sign(plan(fixture, 9))] {
        let error = validate(fixture, &again).expect_err("a scheduled step");
        assert!(format!("{error:?}").contains("already scheduled"));
    }
    assert_eq!(
        attest_by_first_validators(fixture, &first_change, 3),
        [true, true, true]
    );
    advance_to(fixture, first_change.effective_height);
    assert_eq!(
        status(fixture, &first_change),
        ChangeSetStatusV1::Lapsed(first_change.effective_height),
    );
    assert_eq!(selected(fixture), parliament);
    assert!(!runs_baseline(fixture));
    assert!(validate(fixture, &first).is_err(), "its height has passed");

    // A new certificate, signed again by all four seats and attested by all four validators,
    // activates at the start of its height and not before.
    let second = sign(plan(fixture, 5));
    let change = second.plan.change_set.clone();
    let (time, signed) = schedule_transaction(fixture, second.clone());
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);
    assert_eq!(
        attest_by_transactions(fixture, &change),
        [true, true, true, true]
    );
    advance_to(fixture, change.effective_height - 1);
    assert!(!runs_baseline(fixture));
    advance_to(fixture, change.effective_height);
    assert_eq!(
        status(fixture, &change),
        ChangeSetStatusV1::Activated(change.effective_height),
    );
    let dual = selected(fixture);
    assert_eq!(dual.id().unwrap(), change.successor);
    assert!(retired_host_profile::restored(&dual));
    assert!(runs_baseline(fixture));

    // It granted nothing else, its receipt is retained, the lineage reads back, and no certificate,
    // this one included, is a further step.
    {
        let view = fixture.chain.state().view();
        assert_eq!(
            taira_testnet_parliament_authority(view.world(), &chain_id, network).unwrap(),
            authority,
        );
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::BaselineHostProfileRestoration)
                .unwrap()
                .as_ref(),
            Some(&second),
        );
        let policy =
            lifecycle_activation::committed_policy(view.world(), network, fixture.chain.height())
                .expect("complete lineage through every step");
        assert_eq!(policy.selection, change.successor);
        assert!(
            keyed_state::taira_next_change_set(
                network,
                view.world().runtime_selection(),
                &PublishedDefinitions(view.world().runtime_definitions()),
                fixture.chain.height() + 5,
                [0x42; 32],
            )
            .is_err()
        );
    }
    for certificate in spent.iter().chain([&first, &second]) {
        assert!(validate(fixture, certificate).is_err());
        let mut later = certificate.plan.clone();
        later.change_set.effective_height = fixture.chain.height() + 5;
        assert!(validate(fixture, &sign(later)).is_err());
    }
    // The chain keeps executing and its State reproduces.
    fixture
        .chain
        .state()
        .verify_replayed_state_commitment()
        .expect("keyed State reproduces");
    let time = fixture.next_time_ms();
    fixture.chain.commit_at(time, Vec::new());
}

#[test]
fn only_a_lapsed_step_accepts_a_new_certificate() {
    let mut fixture = time_ironwood_chain();
    let predecessor = selected(&fixture);

    // Without attestations the adoption's height passes and it lapses, selecting nothing.
    let first = sign(plan(&fixture, 5));
    schedule(&mut fixture, first.clone()).expect("scheduled");
    advance_to(&mut fixture, first.plan.change_set.effective_height);
    assert_eq!(
        status(&fixture, &first.plan.change_set),
        ChangeSetStatusV1::Lapsed(first.plan.change_set.effective_height),
    );
    assert_eq!(selected(&fixture), predecessor);
    assert!(validate(&fixture, &first).is_err(), "its height has passed");

    // A new certificate replaces the step's receipt and activates through the same checks.
    let second = take_step(&mut fixture);
    assert_ne!(
        second.plan.change_set.id().unwrap(),
        first.plan.change_set.id().unwrap()
    );
    assert_eq!(
        status(&fixture, &second.plan.change_set),
        ChangeSetStatusV1::Activated(second.plan.change_set.effective_height),
    );
    {
        let view = fixture.chain.state().view();
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::KernelAdoption)
                .unwrap()
                .as_ref(),
            Some(&second),
        );
    }
    let adopted = selected(&fixture);

    // The cutover lapses the same way and leaves the adoption selected. A direct grant of the
    // name the cutover activates makes it lapse even when every validator attested.
    let holder = account(6);
    let permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::query::CanReadStateRow {
            table: "world.assets".into(),
            key_hex: "00af".into(),
        }
        .into();
    let time = fixture.next_time_ms();
    fixture.chain.setup_world_at(time, {
        let holder = holder.clone();
        move |tx| {
            tx.world
                .account_permissions
                .insert(holder, std::collections::BTreeSet::from([permission]));
        }
    });
    let blocked = take_step(&mut fixture);
    assert_eq!(
        status(&fixture, &blocked.plan.change_set),
        ChangeSetStatusV1::Lapsed(blocked.plan.change_set.effective_height),
    );
    assert_eq!(selected(&fixture), adopted);
    let time = fixture.next_time_ms();
    fixture.chain.setup_world_at(time, move |tx| {
        tx.world.account_permissions.remove(holder);
    });
    let cutover = take_step(&mut fixture);
    assert_eq!(
        status(&fixture, &cutover.plan.change_set),
        ChangeSetStatusV1::Activated(cutover.plan.change_set.effective_height),
    );
    assert!(keyed_state::selected(&selected(&fixture)));
    let view = fixture.chain.state().view();
    assert_eq!(
        retained_certificate(view.world(), KeyedStateStep::ProfileCutover)
            .unwrap()
            .as_ref(),
        Some(&cutover),
    );
    lifecycle_activation::committed_policy(
        view.world(),
        fixture.chain.network_id(),
        fixture.chain.height(),
    )
    .expect("lapsed attempts leave no mark on the lineage");
}

fn schedule_transaction(
    fixture: &mut Fixture,
    certificate: TairaKeyedStateCertificateV1,
) -> (u64, SignedTransaction) {
    let time = fixture.next_time_ms();
    let signed = fixture.chain.sign(
        &key(6),
        [ScheduleTairaKeyedStateV1 { certificate }.into()],
        time - 1,
    );
    (time, signed)
}

fn committee(fixture: &Fixture) -> Vec<PublicKey> {
    fixture
        .chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect()
}

fn attestation_transaction(
    fixture: &mut Fixture,
    attestation: iroha_data_model::runtime::lifecycle::SignedSupportAttestationV1,
    time: u64,
) -> SignedTransaction {
    fixture.chain.sign(
        &key(6),
        [AttestRuntimeSupportV1 { attestation }.into()],
        time - 1,
    )
}

/// An attestation naming `id`, signed by the first validator.
fn forged_attestation(
    fixture: &Fixture,
    change: &ChangeSetV1,
    id: ChangeSetId,
) -> iroha_data_model::runtime::lifecycle::SignedSupportAttestationV1 {
    let committee = committee(fixture);
    SupportAttestationV1 {
        network: change.network,
        root: change.root,
        change_set: id,
        predecessor: change.predecessor,
        successor: change.successor,
        committee: committee_digest(&committee).unwrap(),
        tested_checkpoint: fixture.chain.height(),
        valid_from: change.effective_height,
        valid_until: change.effective_height + 1,
        release: [0x46; 32],
        validator: committee[0].clone(),
    }
    .sign(fixture_keys()[0].private_key())
    .unwrap()
}

/// Commit every validator's own attestation of `change` as ordinary transactions.
fn attest_by_transactions(fixture: &mut Fixture, change: &ChangeSetV1) -> Vec<bool> {
    attest_by_first_validators(fixture, change, fixture_keys().len())
}

/// As [`attest_by_transactions`], by the first `validators` alone.
fn attest_by_first_validators(
    fixture: &mut Fixture,
    change: &ChangeSetV1,
    validators: usize,
) -> Vec<bool> {
    let id = change.id().unwrap();
    let committee = committee(fixture);
    let height = fixture.chain.height();
    let time = fixture.next_time_ms();
    let mut attestations = Vec::new();
    for validator in fixture_keys().into_iter().take(validators) {
        let signed = {
            let view = fixture.chain.state().view();
            sign_support(view.world(), &committee, height, id, &validator, [0x46; 32])
                .expect("the validator supports the scheduled change set")
        };
        attestations.push(attestation_transaction(fixture, signed, time));
    }
    fixture.chain.commit_at(time, attestations)
}

/// The universal root's lane policy refuses runtime-upgrade instructions without a Parliament
/// module, and no such module is configured here, as on Taira. Only attestations of the two change
/// sets the retained certificates scheduled are admitted, through ordinary signed transactions.
#[test]
fn validators_attest_only_the_two_certified_change_sets_by_ordinary_transactions() {
    let mut fixture = time_ironwood_chain();
    let chain_id = fixture.chain.state().view().chain_id.clone();
    fixture_deployment::allow(&chain_id, fixture.chain.network_id());

    let adoption = sign(plan(&fixture, 6));
    let adoption_change = adoption.plan.change_set.clone();
    let adoption_id = adoption_change.id().unwrap();

    // Before a certificate is retained the policy refuses, as every older release does.
    let time = fixture.next_time_ms();
    let forged = forged_attestation(&fixture, &adoption_change, adoption_id);
    let early = attestation_transaction(&mut fixture, forged, time);
    assert_eq!(fixture.chain.commit_at(time, vec![early]), [false]);

    let (time, signed) = schedule_transaction(&mut fixture, adoption.clone());
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);

    // An attestation of any other change set is still refused: a third one, and the cutover
    // before its own certificate is retained.
    let (cutover_id, cutover_shape) = {
        let (taira, mut published) = taira();
        let first = keyed_state::taira_next_change_set(
            fixture.chain.network_id(),
            &taira,
            &published,
            adoption_change.effective_height,
            adoption_change.qualification,
        )
        .unwrap()
        .1;
        assert_eq!(first, adoption_change);
        let applied = first.apply(&taira, &published).unwrap();
        published.extend(applied.published);
        let second = keyed_state::taira_next_change_set(
            fixture.chain.network_id(),
            &applied.selection,
            &published,
            adoption_change.effective_height + 6,
            [0x42; 32],
        )
        .unwrap()
        .1;
        (second.id().unwrap(), second)
    };
    for other in [ChangeSetId([0x77; 32]), cutover_id] {
        let time = fixture.next_time_ms();
        let forged = forged_attestation(&fixture, &cutover_shape, other);
        let unrelated = attestation_transaction(&mut fixture, forged, time);
        assert_eq!(fixture.chain.commit_at(time, vec![unrelated]), [false]);
    }

    // All four validators' own attestations commit as ordinary transactions and it activates.
    assert_eq!(
        attest_by_transactions(&mut fixture, &adoption_change),
        [true, true, true, true],
    );
    advance_to(&mut fixture, adoption_change.effective_height);
    assert_eq!(
        status(&fixture, &adoption_change),
        ChangeSetStatusV1::Activated(adoption_change.effective_height),
    );

    // The cutover's attestations are admitted only once its own certificate is retained.
    let cutover = sign(plan(&fixture, 6));
    let cutover_change = cutover.plan.change_set.clone();
    let time = fixture.next_time_ms();
    let forged = forged_attestation(&fixture, &cutover_change, cutover_change.id().unwrap());
    let early = attestation_transaction(&mut fixture, forged, time);
    assert_eq!(fixture.chain.commit_at(time, vec![early]), [false]);
    let (time, signed) = schedule_transaction(&mut fixture, cutover.clone());
    assert_eq!(fixture.chain.commit_at(time, vec![signed]), [true]);
    assert_eq!(
        attest_by_transactions(&mut fixture, &cutover_change),
        [true, true, true, true],
    );
    advance_to(&mut fixture, cutover_change.effective_height);
    assert_eq!(
        status(&fixture, &cutover_change),
        ChangeSetStatusV1::Activated(cutover_change.effective_height),
    );
    assert!(keyed_state::selected(&selected(&fixture)));

    // The exemption ends with the two change sets: a later attestation of anything is refused.
    let time = fixture.next_time_ms();
    let forged = forged_attestation(&fixture, &cutover_change, ChangeSetId([0x78; 32]));
    let late = attestation_transaction(&mut fixture, forged, time);
    assert_eq!(fixture.chain.commit_at(time, vec![late]), [false]);
    fixture
        .chain
        .state()
        .verify_replayed_state_commitment()
        .expect("keyed State reproduces");
}

#[test]
fn a_signed_schedule_passes_ordinary_admission_once_and_a_bad_one_stays_unbound() {
    let mut fixture = time_ironwood_chain();
    let chain_id = fixture.chain.state().view().chain_id.clone();
    fixture_deployment::allow(&chain_id, fixture.chain.network_id());

    // A signed but changed plan is the ordinary unbound envelope, on every release: the queue
    // refuses it with the same rejection a release that kept the payload opaque commits.
    let certificate = sign(plan(&fixture, 6));
    let mut tampered = certificate.clone();
    tampered.plan.operation_id = [0x99; 32];
    let (time, bad) = schedule_transaction(&mut fixture, tampered);
    {
        let view = fixture.chain.state().view();
        assert!(!queue_admits(&view, &bad));
        assert_eq!(
            crate::runtime::envelope::first_unadmitted_envelope(
                view.world().runtime_selection(),
                bad.instructions(),
            ),
            Some(RuntimeRejectionV1::DefinitionInactive {
                wire_id: ScheduleTairaKeyedStateV1::WIRE_ID.to_owned(),
            }),
        );
    }
    assert_eq!(fixture.chain.commit_at(time, vec![bad]), [false]);

    // A batch carrying the exact certificate is not the direct sole instruction.
    let certificate = sign(plan(&fixture, 6));
    let time = fixture.next_time_ms();
    let padded = fixture.chain.sign(
        &key(6),
        [
            ScheduleTairaKeyedStateV1 {
                certificate: certificate.clone(),
            }
            .into(),
            iroha_data_model::isi::Log::new(iroha_data_model::Level::INFO, "padding".to_owned())
                .into(),
        ],
        time - 1,
    );
    {
        let view = fixture.chain.state().view();
        assert!(!queue_admits(&view, &padded));
    }
    assert_eq!(fixture.chain.commit_at(time, vec![padded]), [false]);

    let certificate = sign(plan(&fixture, 6));
    let (time, good) = schedule_transaction(&mut fixture, certificate.clone());
    {
        let view = fixture.chain.state().view();
        assert!(queue_admits(&view, &good));
    }
    assert_eq!(fixture.chain.commit_at(time, vec![good]), [true]);
    assert_eq!(
        status(&fixture, &certificate.plan.change_set),
        ChangeSetStatusV1::Scheduled,
    );
    {
        let view = fixture.chain.state().view();
        assert_eq!(
            retained_certificate(view.world(), KeyedStateStep::KernelAdoption)
                .unwrap()
                .as_ref(),
            Some(&certificate),
        );
        assert!(
            retained_certificate(view.world(), KeyedStateStep::ProfileCutover)
                .unwrap()
                .is_none()
        );
    }

    // The same plan cannot be scheduled again: it is an unbound envelope from now on.
    let (time, again) = schedule_transaction(&mut fixture, certificate.clone());
    {
        let view = fixture.chain.state().view();
        assert!(!queue_admits(&view, &again));
    }
    assert_eq!(fixture.chain.commit_at(time, vec![again]), [false]);

    // An ordinary transaction after it finds no leftover boundary.
    let time = fixture.next_time_ms();
    let ordinary = fixture.chain.sign(
        &key(6),
        [
            iroha_data_model::isi::Log::new(iroha_data_model::Level::INFO, "after".to_owned())
                .into(),
        ],
        time - 1,
    );
    assert_eq!(fixture.chain.commit_at(time, vec![ordinary]), [true]);
}

/// The two keyed policy cells must preserve the bytes committed by release R. The original
/// Nexus quotas now occupy immutable V1 slots, and the pipeline encodes its gas budget in the
/// same u64 slot as the predecessor's cycle ceiling.
#[test]
fn the_keyed_policy_cells_retain_the_five_public_release_default_values() {
    use iroha_config::parameters::actual::{NexusConsensusQuotaSlotsV1, Pipeline};

    let slots = NexusConsensusQuotaSlotsV1::FROZEN;
    assert_eq!(slots.max_plaintext_bytes_per_model, 68_719_476_736_u64);
    assert_eq!(slots.max_chunk_count_per_model, 16_384_u32);
    assert_eq!(slots.ingest_quota_max_count_per_account, 1_024_u64);
    assert_eq!(slots.ingest_quota_max_bytes_per_account, 68_719_476_736_u64);
    assert_eq!(Pipeline::default().quarantine_tx_max_gas, 0_u64);
}

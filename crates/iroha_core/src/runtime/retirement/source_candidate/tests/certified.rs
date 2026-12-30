//! Join original parent and registered-child publications to actual native retirement writes.
//!
//! Parent approval uses the producer tests' explicit scheduled-record setup corridor. Child
//! approval uses its signed genesis administrators. Activation, validator support, startup
//! floors, retirement writes, registration, anchors and original State cuts use their real
//! owners. This tests the evidence join, not Parliament approval or source-removed replay.

use super::*;
use crate::runtime::{
    catalog::additions,
    change_set::{PublishedDefinitions, record_attestation},
    child_admin::certified_tests as child_fixture,
};
use crate::sumeragi::test_chain::fixture_keys;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{AccountAddress, AccountId},
    isi::{
        InstructionBox,
        child_runtime::AttestChildRuntimeSupportV1,
        private_dataspace::{AnchorPrivateDataspace, RegisterPrivateDataspace},
        runtime_boundary::RaiseRuntimeStartupFloorV1,
        runtime_retirement::RetireRuntimeDefinitionV1,
    },
    parameter::{Parameter, RuntimeCheckpointPolicyV1},
    runtime::{
        checkpoint::{StartupFloorAttestationV1, StartupFloorV1},
        child_admin::{
            ChildAdminSignatureV1, ChildRuntimeAdminActionV1, ChildRuntimeAdminCertificateV1,
            ChildRuntimeAdminPlanV1, MAX_CHILD_ADMIN_CERTIFICATE_BYTES_V1,
            MAX_CHILD_ADMIN_SIGNERS_V1,
        },
        lifecycle::{
            ChangeSetEndorsementV1, ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1,
            RestrictionKindV1, RuntimeNoticeV1, SelectionTransitionV1, SupportAttestationV1,
        },
    },
    sns::{NameControllerV1, NameRecordV1},
};
use iroha_model_base::metadata::Metadata;
use norito::codec::Encode as _;
use std::collections::BTreeSet;

mod rehearsal;

const ALIAS: &str = "retirement-child";

fn payer() -> KeyPair {
    KeyPair::from_seed(vec![0xCE; 32], Algorithm::Ed25519)
}

fn checkpoint_policy() -> Parameter {
    Parameter::Custom(
        RuntimeCheckpointPolicyV1 {
            cadence_ms: 1,
            retain_all_ms: 10_000,
            retain_spacing_ms: 0,
            recovery_window_ms: 1,
            floor_notice_ms: 0,
        }
        .to_custom_parameter()
        .unwrap(),
    )
}

fn seed_parent_alias(world: &mut World) {
    let owner = AccountId::new(payer().public_key().clone());
    let lease = NameRecordV1::new(
        crate::sns::selector_for_dataspace_alias(ALIAS).unwrap(),
        owner.clone(),
        vec![NameControllerV1::account(
            &AccountAddress::from_account_id(&owner).unwrap(),
        )],
        0,
        0,
        1_000_000,
        2_000_000,
        3_000_000,
        Metadata::default(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        crate::sns::record_storage_key(&lease.selector),
        lease.encode(),
    );
}

fn parent_config(seed_world: impl FnOnce(&mut World)) -> TestChainConfig {
    let mut world = World::new();
    crate::runtime::activate_additions_for_testing(&world, additions::RUNTIME_LIFECYCLE.module)
        .unwrap();
    seed_world(&mut world);
    let mut config = TestChainConfig::new(world, 1_000);
    config.clock_bootstrap_in_genesis = true;
    config.genesis_parameters.extend([
        checkpoint_policy(),
        Parameter::Custom(
            PrivateDataspaceAdmissionPolicy {
                max_registered_roots: 1,
                max_roots_per_owner: 1,
            }
            .into_custom_parameter()
            .unwrap(),
        ),
    ]);
    config
}

fn next_time(chain: &CertifiedTestChain) -> u64 {
    1_000 + chain.height() * 1_000
}

fn submit(chain: &mut CertifiedTestChain, instructions: Vec<InstructionBox>) {
    let at = next_time(chain);
    let transaction = chain.sign(&payer(), instructions, at - 1);
    assert_eq!(
        chain.commit_at(at, vec![transaction]),
        [true],
        "rejected at height {}: {:?}",
        chain.height(),
        chain.committed(chain.height()).block().execution_outputs()
    );
}

fn advance(chain: &mut CertifiedTestChain) {
    // An empty supplied list makes this fixture sign real clock work; no empty block is made.
    chain.commit_at(next_time(chain), Vec::new());
}

fn reviewed_aliases() -> (
    ImplementationCodeV1,
    BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    let catalog = crate::runtime::release_catalog().unwrap();
    let owner = catalog
        .definitions
        .values()
        .filter_map(code)
        .find(|code| {
            matches!(code, ImplementationCodeV1::Native { module, .. }
            if module == additions::ACCOUNT_SIGNING_KEYS.module)
        })
        .unwrap()
        .clone();
    let aliases: BTreeMap<_, _> = catalog
        .definitions
        .iter()
        .filter(|(_, descriptor)| code(descriptor) == Some(&owner))
        .map(|(id, descriptor)| (*id, descriptor.clone()))
        .collect();
    assert!(!aliases.is_empty());
    (owner, aliases)
}

/// Every native code identity of the release with all of its compiled copies.
fn native_owners() -> BTreeMap<ImplementationCodeV1, BTreeMap<DefinitionId, DefinitionDescriptorV1>>
{
    let mut owners = BTreeMap::<_, BTreeMap<_, _>>::new();
    for (id, descriptor) in &crate::runtime::release_catalog().unwrap().definitions {
        if let Some(owner @ ImplementationCodeV1::Native { .. }) = code(descriptor) {
            owners
                .entry(owner.clone())
                .or_default()
                .insert(*id, descriptor.clone());
        }
    }
    owners
}

/// The retirement addition's own activation on `chain`'s root.
fn retirement_activation(chain: &CertifiedTestChain) -> ChangeSetV1 {
    crate::runtime::draft_addition(
        chain.state().view().world(),
        chain.network_id(),
        match chain.root_scope() {
            SumeragiRootScope::Global => additions::RUNTIME_RETIREMENT.module,
            SumeragiRootScope::Dataspace { .. } => {
                crate::runtime::catalog::child_retirement::MODULE
            }
        },
        chain.height() + 4,
        [0x6A; 32],
    )
    .unwrap()
}

/// Add the governed exclusion of every compiled copy in `aliases` to `change`.
///
/// Each service addition compiles one more copy of every native implementation per services
/// profile, so an owner has as many copies as the release has profiles. A root publishes only
/// what it may select. Where neither the root nor `change` holds a copy, one is published to
/// stand for that; the root never published the others and excludes them by identity, so the
/// change carries none of their descriptors.
fn exclude_aliases(
    chain: &CertifiedTestChain,
    change: &mut ChangeSetV1,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    let view = chain.state().view();
    let mut published: BTreeMap<_, _> = change
        .publish
        .drain(..)
        .map(|descriptor| (descriptor.id().unwrap(), descriptor))
        .collect();
    let held = aliases.keys().any(|id| {
        view.world().runtime_definitions().get(id).is_some() || published.contains_key(id)
    });
    if let Some((id, descriptor)) = aliases.iter().next().filter(|_| !held) {
        published.insert(*id, descriptor.clone());
    }
    for id in aliases.keys() {
        // These explicit ordered exclusions are approved with the change. Neither publishing
        // inactive code nor leaving it unpublished is sufficient; the producer retains this
        // exact governed intent.
        change.transitions.extend([
            SelectionTransitionV1::Restrict {
                definition: *id,
                restriction: RestrictionKindV1::Disabled,
            },
            SelectionTransitionV1::Deactivate(*id),
        ]);
    }
    change.publish = published.into_values().collect();
}

fn retirement_change(
    chain: &CertifiedTestChain,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) -> ChangeSetV1 {
    let mut change = retirement_activation(chain);
    exclude_aliases(chain, &mut change, aliases);
    let view = chain.state().view();
    let selected = view.world().runtime_selection();
    assert!(
        aliases.keys().all(|id| !selected.active.contains(id)),
        "the reviewed native owner is unused"
    );
    let applied = change
        .apply(
            selected,
            &PublishedDefinitions(view.world().runtime_definitions()),
        )
        .expect("inactive exclusions preserve the independently drafted successor");
    assert_eq!(
        aliases
            .keys()
            .filter(|id| applied.published.contains_key(*id))
            .count(),
        1,
        "the change publishes one copy and names the others by identity"
    );
    change
}

fn assert_activated(chain: &CertifiedTestChain, change: &ChangeSetV1) {
    let view = chain.state().view();
    let record = view
        .world()
        .runtime_change_sets()
        .get(&change.id().unwrap())
        .expect("the original submitted change must have a permanent record");
    assert_eq!(&record.change_set, change);
    assert_eq!(
        record.status,
        ChangeSetStatusV1::Activated(change.effective_height)
    );
    assert_eq!(
        view.world().runtime_selection().id().unwrap(),
        change.successor
    );
}

fn activate_parent(chain: &mut CertifiedTestChain, change: ChangeSetV1) {
    let mut record = ChangeSetRecordV1 {
        support_window_blocks: std::num::NonZeroU64::MIN,
        change_set: change.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: 1,
        approved_ms: 0,
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 0,
            approval_cushion_ms: 0,
        },
        attestations: Vec::new(),
    };
    for validator in fixture_keys() {
        record_attestation(
            &mut record,
            SupportAttestationV1 {
                network: chain.network_id(),
                root: change.root,
                change_set: change.id().unwrap(),
                predecessor: change.predecessor,
                successor: change.successor,
                tested_checkpoint: 1,
                valid_from: 0,
                valid_until: u64::MAX,
                release: [0x6B; 32],
                validator: validator.public_key().clone(),
            }
            .sign(validator.private_key())
            .unwrap(),
        );
    }
    // Same explicit upstream-approval fixture corridor as producer/tests.rs. No selection,
    // census, receipt, certificate or execution result is manufactured here.
    chain.setup_world_at(next_time(chain), |tx| {
        tx.world
            .runtime_change_sets
            .insert(change.id().unwrap(), record);
    });
    while chain.height() < change.effective_height {
        advance(chain);
    }
    assert_activated(chain, &change);
}

fn activate_child(chain: &mut CertifiedTestChain, mut change: ChangeSetV1) {
    // Retain the complete ordered exclusions. Publish descriptors under the
    // current selection before certifying the transition that uses them.
    child_fixture::publish_descriptors(chain, &mut change, &payer());
    activate_child_change(chain, change);
}

fn activate_child_change(chain: &mut CertifiedTestChain, mut change: ChangeSetV1) {
    change.effective_height = chain.height() + 4;
    {
        let view = chain.state().view();
        change
            .apply(
                view.world().runtime_selection(),
                &PublishedDefinitions(view.world().runtime_definitions()),
            )
            .expect("each approved child change must independently derive its successor");
    }
    let action = child_fixture::action(
        chain,
        ChildRuntimeAdminActionV1::Schedule {
            change_set: change.clone(),
            provenance: Vec::new(),
        },
    );
    let at = next_time(chain);
    let signed = chain.sign(&payer(), [action], at - 1);
    // The schedule carries an entire threshold certificate. Check the exact
    // signed frame against the same ceiling as child_admin::direct::capture_direct.
    crate::query::signer_check::native_signed_transaction_frame_within_attempt_v1(
        &signed,
        child_fixture::MAX_CHILD_ADMIN_CARRIER_BYTES_V1,
    )
    .expect("each threshold-approved schedule fits the original child relayer limit");
    assert_eq!(chain.commit_at(at, vec![signed]), [true]);
    let committee: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect();
    let at = next_time(chain);
    let transactions = fixture_keys()
        .iter()
        .map(|validator| {
            let attestation = crate::runtime::attestation::sign_support(
                chain.state().view().world(),
                &committee,
                chain.height(),
                change.id().unwrap(),
                validator,
                [0x6C; 32],
            )
            .unwrap();
            chain.sign(
                &payer(),
                [AttestChildRuntimeSupportV1 { attestation }.into()],
                at - 1,
            )
        })
        .collect();
    assert_eq!(chain.commit_at(at, transactions), [true; 4]);
    while chain.height() < change.effective_height {
        advance(chain);
    }
    assert_activated(chain, &change);
}

#[test]
fn a_threshold_approved_change_with_an_unchanged_selection_still_requires_activation() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let config = child_fixture::config_for_root(root().network, DataSpaceId::new(17));
            let mut child = CertifiedTestChain::start(config).unwrap();
            let mut change = retirement_activation(&child);
            assert!(!change.publish.is_empty());
            change.publish.truncate(1);
            change.transitions.clear();
            change.successor = change.predecessor;
            let approval = child_fixture::action(
                &child,
                ChildRuntimeAdminActionV1::Schedule {
                    change_set: change.clone(),
                    provenance: Vec::new(),
                },
            );
            submit(&mut child, vec![approval]);
            while child.height() < change.effective_height {
                advance(&mut child);
            }
            let view = child.state().view();
            let record = view
                .world()
                .runtime_change_sets()
                .get(&change.id().unwrap())
                .unwrap();
            assert_eq!(&record.change_set, &change);
            assert_eq!(
                record.status,
                ChangeSetStatusV1::Lapsed(change.effective_height)
            );
            assert_eq!(
                view.world().runtime_selection().id().unwrap(),
                change.successor
            );
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    assert_activated(&child, &change);
                }))
                .is_err()
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

/// Use the actual kernel adoption and profile cutover. In particular the
/// child's signed genesis must start on its prescribed foundation.
fn activate_keyed(
    chain: &mut CertifiedTestChain,
    activate: fn(&mut CertifiedTestChain, ChangeSetV1),
) {
    for marker in [0x68, 0x69] {
        let change = crate::runtime::draft_addition(
            chain.state().view().world(),
            chain.network_id(),
            iroha_data_model::runtime::keyed_state::PROFILE_NAME,
            chain.height() + 4,
            [marker; 32],
        )
        .unwrap();
        activate(chain, change);
    }
    assert!(crate::runtime::keyed_state::selected(
        chain.state().world_view().runtime_selection()
    ));
}

fn activate_retirement_roots(
    parent: &mut CertifiedTestChain,
    child: &mut CertifiedTestChain,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    // The parent's explicit approval fixture can publish only a World cut.
    // Carry the approved retirement census across the governed keyed switch.
    // The child schedules with signed admin instructions on the keyed root.
    let parent_change = retirement_change(parent, aliases);
    activate_parent(parent, parent_change);
    activate_keyed(parent, activate_parent);
    activate_keyed(child, activate_child);
    let child_change = retirement_change(child, aliases);
    activate_child(child, child_change);
}

fn retire(
    chain: &mut CertifiedTestChain,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    retire_with_checkpoint(chain, aliases, |_| {});
}

fn signed_floor(chain: &CertifiedTestChain, network: NetworkId) -> RaiseRuntimeStartupFloorV1 {
    let block = chain.committed(chain.height());
    let floor = StartupFloorV1 {
        network,
        height: chain.height(),
        block_hash: *block.block_hash().as_ref(),
        committed_ms: block.block_time_ms(),
    };
    let mut attestations: Vec<_> = fixture_keys()
        .iter()
        .map(|key| {
            StartupFloorAttestationV1 {
                floor: floor.id().unwrap(),
                validator: key.public_key().clone(),
            }
            .sign(key.private_key())
            .unwrap()
        })
        .collect();
    attestations
        .sort_by(|left, right| left.attestation.validator.cmp(&right.attestation.validator));
    RaiseRuntimeStartupFloorV1 {
        floor,
        attestations,
    }
}

fn verify_retirement_contexts(chain: &CertifiedTestChain) {
    use crate::smartcontracts::Execute;
    use iroha_data_model::{
        events::execute_trigger::{ExecuteTriggerEvent, ExecuteTriggerEventFilter},
        isi::Register,
        trigger::{
            Trigger, TriggerId,
            action::{Action, Repeats},
        },
    };
    let SumeragiRootScope::Dataspace { dataspace_id, .. } = chain.root_scope() else {
        panic!("private root");
    };
    // The callback executes in the next block. Its floor still attests to
    // the committed tip, which is the keyed predecessor of this proposal.
    let proposal = chain.proposal(None, Vec::new());
    let mut block = chain.state().block(proposal.header());
    let mut tx = block.transaction_for_callback_testing();
    tx.current_dataspace_id = Some(dataspace_id);
    tx.world.current_dataspace_id = Some(dataspace_id);
    let instruction: InstructionBox = signed_floor(chain, chain.network_id()).into();
    let canonical = tx.world.runtime_selection.canonical().clone();
    tx.world.runtime_selection.set_executing(Some(canonical));
    let check = |tx: &mut crate::state::StateTransaction<'_, '_>| {
        crate::runtime::child_admin::review_scope(&instruction, tx).unwrap()
    };
    assert_eq!(
        tx.world.runtime_selection.get(),
        tx.world.runtime_selection.canonical()
    );
    assert!(
        check(&mut tx)
            .unwrap_err()
            .to_string()
            .contains("ordinary root execution context")
    );
    tx.world.runtime_selection.set_executing(None);
    check(&mut tx).unwrap();

    let authority = AccountId::new(payer().public_key().clone());
    let trigger_id: TriggerId = "retained_floor".parse().unwrap();
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            vec![instruction.clone()],
            Repeats::Exactly(1),
            authority.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(trigger_id.clone())
                .under_authority(authority.clone()),
        )
        .unwrap(),
    );
    Register::trigger(trigger)
        .execute(&authority, &mut tx)
        .unwrap();
    let callback = tx
        .execute_called_trigger(
            &trigger_id,
            &ExecuteTriggerEvent {
                trigger_id: trigger_id.clone(),
                authority,
                args: Default::default(),
            },
        )
        .unwrap_err();
    assert!(
        format!("{callback:?}").contains("ordinary direct execution"),
        "{callback:?}"
    );
    assert!(crate::runtime::checkpoint::latest_floor(&*tx.world).is_none());

    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    let result = norito::core::with_decode_limits_scope(limits, || check(&mut tx));
    assert!(result.is_err());
    let original = tx
        .borrow_execution_deferral()
        .unwrap()
        .decode_refusal()
        .unwrap()
        .clone();
    let owner = tx.take_execution_deferral().unwrap();
    assert_eq!(owner.decode_refusal(), Some(&original));
    assert!(tx.is_execution_deferred());
}

fn require_refusal(chain: &mut CertifiedTestChain, instruction: InstructionBox, expected: &str) {
    let at = next_time(chain);
    let transaction = chain.sign(&payer(), [instruction], at - 1);
    assert_eq!(chain.commit_at(at, vec![transaction]), [false]);
    let committed = chain.committed(chain.height());
    let result = committed
        .block()
        .network_execution_output_at(0)
        .unwrap()
        .1
        .result();
    assert!(format!("{result:?}").contains(expected), "{result:?}");
}

#[test]
fn child_retirement_scope_retains_original_authorities() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let parent = root().network;
            let mut config = child_fixture::config_for_root(parent, DataSpaceId::new(17));
            config.genesis_parameters.push(checkpoint_policy());
            let mut child = CertifiedTestChain::start(config).unwrap();
            advance(&mut child);
            let ordinary = signed_floor(&child, child.network_id());
            require_refusal(
                &mut child,
                ordinary.into(),
                "a history boundary requires keyed State",
            );
            let current =
                child.state().view().world().runtime_selection().bindings[0].implementation;
            let finalize: InstructionBox = RetireRuntimeDefinitionV1 {
                definition: current,
            }
            .into();
            require_refusal(
                &mut child,
                finalize,
                r#"DefinitionInactive { wire_id: "iroha.runtime.retirement.finalize.v1" }"#,
            );

            // The ordinary lifecycle and retirement services own local history.
            // Their selection grants neither a keyed boundary nor an exclusion.
            let mut ordinary_service = crate::runtime::draft_addition(
                child.state().view().world(),
                child.network_id(),
                additions::RUNTIME_RETIREMENT.module,
                child.height() + 4,
                [0x6D; 32],
            )
            .unwrap();
            child_fixture::publish_descriptors(&mut child, &mut ordinary_service, &payer());
            activate_child_change(&mut child, ordinary_service);
            let floor = signed_floor(&child, child.network_id());
            require_refusal(
                &mut child,
                floor.into(),
                "a history boundary requires keyed State",
            );
            // The activation replaces the predecessor implementations. Refuse
            // retirement of a currently bound definition, not its excluded predecessor.
            let current =
                child.state().view().world().runtime_selection().bindings[0].implementation;
            require_refusal(
                &mut child,
                RetireRuntimeDefinitionV1 {
                    definition: current,
                }
                .into(),
                "no retained governed exclusion",
            );

            activate_keyed(&mut child, activate_child);

            let aliases = reviewed_aliases().1.into_iter().take(1).collect();
            let change = retirement_change(&child, &aliases);
            activate_child(&mut child, change);
            let authority = child
                .state()
                .view()
                .world()
                .runtime_child_admin_state()
                .clone();
            verify_retirement_contexts(&child);
            let wrong_network = signed_floor(&child, parent);
            require_refusal(
                &mut child,
                wrong_network.into(),
                "startup floor names another child network",
            );
            let mut missing = signed_floor(&child, child.network_id());
            missing.attestations.pop().unwrap();
            require_refusal(
                &mut child,
                missing.into(),
                "one valid statement from every committee member",
            );
            assert!(
                crate::runtime::checkpoint::latest_floor(child.state().view().world()).is_none()
            );
            let current =
                child.state().view().world().runtime_selection().bindings[0].implementation;
            require_refusal(
                &mut child,
                RetireRuntimeDefinitionV1 {
                    definition: current,
                }
                .into(),
                "no retained governed exclusion",
            );
            retire(&mut child, &aliases);
            assert_eq!(
                child.state().view().world().runtime_child_admin_state(),
                &authority
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

fn retire_with_checkpoint(
    chain: &mut CertifiedTestChain,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    checkpoint: impl FnOnce(&CertifiedTestChain),
) {
    advance(chain); // The floor must exceed every alias's conservative first-census height.
    checkpoint(chain);
    let floor = signed_floor(chain, chain.network_id());
    submit(chain, vec![floor.into()]);
    submit(
        chain,
        aliases
            .keys()
            .map(|id| RetireRuntimeDefinitionV1 { definition: *id }.into())
            .collect(),
    );
    let view = chain.state().view();
    for id in aliases.keys() {
        let proof = crate::runtime::retirement::receipt_proof(&view, *id)
            .unwrap()
            .expect("original native retirement write is archived");
        assert_eq!(proof.receipt.receipt_height, chain.height());
        // A published copy was conservatively counted as needed at its first census; a copy
        // this root never published was needed at no height.
        match proof.receipt.last_required {
            Some(last) => {
                assert!(view.world().runtime_definitions().get(id).is_some());
                assert!(last < proof.receipt.startup_floor.height);
            }
            None => assert!(view.world().runtime_definitions().get(id).is_none()),
        }
    }
    let published = aliases
        .keys()
        .filter(|id| view.world().runtime_definitions().get(id).is_some())
        .count();
    assert_eq!(published, 1, "the other copies were retired by identity");
}

fn anchor_instruction(
    child: &CertifiedTestChain,
    registration: &PrivateDataspaceRegistration,
    height: u64,
) -> InstructionBox {
    AnchorPrivateDataspace {
        dataspace_id: crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap(),
        anchor: norito::encode_canonical(
            &PrivateDataspaceAnchor::from_certificate(
                registration,
                child
                    .committed(height)
                    .block()
                    .commit_certificate()
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
    }
    .into()
}

/// A reviewed retirement excludes every compiled copy of one native owner in one governed
/// change, and a founded child authorizes that change with one administrator certificate. So
/// the retirement of each native owner of the release must fit one, with the retirement
/// addition's own activation and every bounded certificate field at its maximum.
#[test]
fn every_native_owner_retirement_fits_one_child_admin_certificate() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(verify_every_owner_fits)
        .unwrap()
        .join()
        .unwrap();
}

fn verify_every_owner_fits() {
    let parent = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"retirement certificate bound parent"),
    ));
    let home = crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap();
    let child = CertifiedTestChain::start(child_fixture::config_for_root(parent, home)).unwrap();
    let activation = retirement_activation(&child);
    let plan_for = |change_set: ChangeSetV1, provenance| {
        let view = child.state().view();
        let authority = view.world().runtime_child_admin_state().as_ref().unwrap();
        ChildRuntimeAdminPlanV1 {
            root: authority.root,
            policy_id: authority.policy.id().unwrap(),
            policy_revision: authority.policy.revision,
            nonce: authority.next_nonce,
            valid_from: child.height() + 1,
            valid_until: child.height() + 20,
            action: ChildRuntimeAdminActionV1::Schedule {
                change_set,
                provenance,
            },
        }
    };
    let frame = |plan: &ChildRuntimeAdminPlanV1| norito::canonical_frame_len(plan).unwrap();
    let base = frame(&plan_for(activation.clone(), Vec::new()));

    let owners = native_owners();
    assert!(owners.values().any(|aliases| aliases.len() > 1));
    let mut widest: Option<(usize, ChangeSetV1)> = None;
    for (owner, aliases) in &owners {
        let mut change = activation.clone();
        exclude_aliases(&child, &mut change, aliases);
        assert!(
            change.publish.len() <= activation.publish.len() + 1,
            "a retirement names the copies a root never published; it does not publish them"
        );
        let plan = plan_for(change.clone(), Vec::new());
        plan.validate().unwrap_or_else(|error| {
            panic!(
                "retiring {owner:?} with {} compiled copies: {error}",
                aliases.len()
            )
        });
        let bytes = frame(&plan);
        if widest.as_ref().is_none_or(|(most, _)| bytes > *most) {
            widest = Some((bytes, change));
        }
    }
    let (bytes, change) = widest.unwrap();

    // Endorsements and signatures add the same bytes to every plan, so the widest plan decides
    // for all owners. ML-DSA-87 has the largest keys and signatures the release signs with.
    let mut keys: Vec<_> = (0..MAX_CHILD_ADMIN_SIGNERS_V1)
        .map(|seed| {
            KeyPair::from_seed(
                vec![u8::try_from(seed + 1).unwrap(); 32],
                Algorithm::MlDsa87,
            )
        })
        .collect();
    keys.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    let id = change.id().unwrap();
    let provenance = keys
        .iter()
        .map(|key| {
            ChangeSetEndorsementV1::sign(id, key.public_key().clone(), key.private_key()).unwrap()
        })
        .collect();
    let plan = plan_for(change, provenance);
    let signatures = keys
        .iter()
        .map(|key| ChildAdminSignatureV1::sign(&plan, key).unwrap())
        .collect();
    let certificate = ChildRuntimeAdminCertificateV1 { plan, signatures };
    certificate
        .verify_signatures()
        .expect("the widest retirement fits a certificate at every maximum");
    let full = norito::canonical_frame_len(&certificate).unwrap();
    assert!(full <= MAX_CHILD_ADMIN_CERTIFICATE_BYTES_V1);

    // One more compiled copy costs its identity, and a root's retirement history holds at most
    // `MAX_RETIREMENT_DEFINITIONS` identities. The widest certificate has room for every
    // exclusion a history can ever record, so further service additions cannot outgrow it.
    let mut census = activation.clone();
    census.transitions.extend(
        (0..iroha_data_model::runtime::retirement::MAX_RETIREMENT_DEFINITIONS).flat_map(|n| {
            let id = DefinitionId(iroha_crypto::Hash::new(n.to_le_bytes()).into());
            [
                SelectionTransitionV1::Restrict {
                    definition: id,
                    restriction: RestrictionKindV1::Disabled,
                },
                SelectionTransitionV1::Deactivate(id),
            ]
        }),
    );
    let census = plan_for(census, Vec::new());
    census.validate().unwrap();
    let every_identity = frame(&census) - base;
    assert!(
        full + every_identity <= MAX_CHILD_ADMIN_CERTIFICATE_BYTES_V1,
        "{} native owners: widest plan {bytes} B, {full} B at every maximum, and \
         {every_identity} B to exclude a whole history by identity exceed one certificate",
        owners.len()
    );
}

#[test]
fn original_parent_and_registered_child_receipts_join_every_reviewed_native_alias() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(verify_certified_join)
        .unwrap()
        .join()
        .unwrap();
}

fn verify_certified_join() {
    let (owner, mut aliases) = reviewed_aliases();
    let mut parent = CertifiedTestChain::start(parent_config(seed_parent_alias)).unwrap();
    let home = crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap();
    let mut config = child_fixture::config_for_root(parent.network_id(), home);
    config.genesis_parameters.push(checkpoint_policy());
    let mut child = CertifiedTestChain::start(config).unwrap();
    activate_keyed(&mut child, activate_child);
    let mut parent_change = retirement_change(&parent, &aliases);
    let mut child_change = retirement_change(&child, &aliases);
    let compiled_id = *aliases.keys().next().unwrap();
    // The child publishes a distinct, inactive descriptor of this owner. Its parent
    // knows only the ID. Neither the parent's definitions nor this release's catalog
    // can supply this alias to the source inventory. Both roots must exclude it.
    let mut local = child_change
        .publish
        .iter()
        .find(|value| code(value) == Some(&owner))
        .unwrap()
        .clone();
    let DefinitionDescriptorV1::Implementation(implementation) = &mut local else {
        unreachable!()
    };
    implementation.limits.max_gas = implementation.limits.max_gas.checked_sub(1).unwrap();
    let local_id = local.id().unwrap();
    assert!(
        !crate::runtime::release_catalog()
            .unwrap()
            .definitions
            .contains_key(&local_id)
    );
    child_change
        .publish
        .retain(|value| code(value) != Some(&owner));
    child_change.publish.push(local.clone());
    child_change
        .publish
        .sort_by_cached_key(|value| value.id().unwrap());
    for change in [&mut parent_change, &mut child_change] {
        change.transitions.extend([
            SelectionTransitionV1::Restrict {
                definition: local_id,
                restriction: RestrictionKindV1::Disabled,
            },
            SelectionTransitionV1::Deactivate(local_id),
        ]);
    }
    assert!(aliases.insert(local_id, local).is_none());
    // Publish the World-only approval fixture before switching the parent
    // to keyed State, just as in activate_retirement_roots.
    activate_parent(&mut parent, parent_change);
    activate_keyed(&mut parent, activate_parent);
    activate_child(&mut child, child_change);
    retire(&mut parent, &aliases);
    retire(&mut child, &aliases);

    let registration = PrivateDataspaceRegistration::new(
        child.root_scope(),
        child.state().query_view().chain_id().clone(),
        child.network_id(),
        child.committed(1).result().0,
        authenticated_genesis(child.genesis())
            .unwrap()
            .into_parts()
            .0,
    )
    .unwrap();
    let mut instructions = vec![
        RegisterPrivateDataspace {
            alias: ALIAS.into(),
            expected_ownership_generation: 1,
            registration: norito::encode_canonical(&registration).unwrap(),
        }
        .into(),
    ];
    instructions.extend(
        (2..=child.height()).map(|height| anchor_instruction(&child, &registration, height)),
    );
    submit(&mut parent, instructions);

    let (directory, manifest, request) = source_fixture(owner);
    let sources = source_ownership::check_sources(
        directory.path(),
        &manifest,
        source_ownership::manifest_digest(&manifest).unwrap(),
        &request,
        SourceReadLimits {
            max_file_bytes: 4096,
            max_total_bytes: 4096,
        },
    )
    .unwrap();
    let parent_state = parent.state().clone();
    let child_state = child.state().clone();
    let parent_cut = parent_state.runtime_retirement_cut().unwrap();
    let child_cuts = [child_state.runtime_retirement_cut().unwrap()];
    let parent_root = original_root(parent_cut.view()).unwrap();
    let child_root = original_root(child_cuts[0].view()).unwrap();
    let proofs: BTreeMap<_, _> = aliases
        .keys()
        .map(|id| {
            (
                *id,
                [&parent, &child].map(|chain| {
                    crate::runtime::retirement::receipt_proof(&chain.state().view(), *id)
                        .unwrap()
                        .unwrap()
                }),
            )
        })
        .collect();
    let index = |root| {
        if root == parent_root {
            0
        } else {
            assert_eq!(
                root, child_root,
                "proof lookup cannot substitute its own root"
            );
            1
        }
    };
    let read = |id, root| {
        proofs
            .get(&id)
            .map(|receipts| receipts[index(root)].clone())
    };
    let mut visited = BTreeSet::new();
    let evidence = verify_source_candidate(&sources, &parent_cut, &child_cuts, &mut |id, root| {
        assert!(
            visited.insert((id, index(root))),
            "every root/alias is visited once"
        );
        Ok(read(id, root))
    })
    .unwrap();
    assert_eq!(evidence.owners(), 1);
    assert_eq!(evidence.aliases(), aliases.len());
    assert_eq!(evidence.roots(), 2);
    assert_eq!(visited.len(), aliases.len() * 2);
    evidence.recheck_sources().unwrap();

    assert_eq!(proofs[&local_id][0].receipt.last_required, None);
    assert!(proofs[&local_id][1].receipt.last_required.is_some());
    for missing in [
        (compiled_id, child_root),
        (local_id, parent_root),
        (local_id, child_root),
    ] {
        assert!(
            verify_source_candidate(&sources, &parent_cut, &child_cuts, &mut |id, root| {
                Ok(((id, root) != missing).then(|| read(id, root)).flatten())
            })
            .is_err(),
            "every alias needs a receipt from each root, even a child-only alias"
        );
    }
    assert!(
        verify_source_candidate(&sources, &parent_cut, &[], &mut |_, _| {
            panic!("missing registered root refuses before receipt lookup")
        })
        .is_err()
    );

    advance(&mut child);
    let new_child_cuts = [child_state.runtime_retirement_cut().unwrap()];
    assert!(
        verify_source_candidate(&sources, &parent_cut, &new_child_cuts, &mut |_, _| {
            panic!("unanchored child cut refuses before receipt lookup")
        })
        .is_err()
    );
    submit(
        &mut parent,
        vec![anchor_instruction(&child, &registration, child.height())],
    );
    let new_parent_cut = parent_state.runtime_retirement_cut().unwrap();
    assert!(
        verify_source_candidate(&sources, &new_parent_cut, &child_cuts, &mut |_, _| {
            panic!("stale child cut refuses before receipt lookup")
        })
        .is_err()
    );
    verify_source_candidate(
        &sources,
        &new_parent_cut,
        &new_child_cuts,
        &mut |id, root| Ok(read(id, root)),
    )
    .expect("the actual newly anchored cuts retain their original receipt carriers");

    // The retained native file owner detects the changed custody before any digest comparison;
    // the join preserves that original I/O refusal, as the source-only recheck does.
    change_retained_source(
        &sources,
        directory.path().join("handler.rs"),
        b"substituted",
    );
    assert!(matches!(
        verify_source_candidate(&sources, &new_parent_cut, &new_child_cuts, &mut |_, _| {
            panic!("changed source refuses before receipt acquisition")
        }),
        Err(CandidateError::Sources(source_ownership::Error::Io { path, source }))
            if path == "handler.rs" && source.kind() == std::io::ErrorKind::Other
    ));
}

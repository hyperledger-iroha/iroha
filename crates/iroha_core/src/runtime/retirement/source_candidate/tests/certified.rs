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
        child_admin::ChildRuntimeAdminActionV1,
        lifecycle::{
            ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RestrictionKindV1, RuntimeNoticeV1,
            SelectionTransitionV1, SupportAttestationV1, committee_digest,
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
    let accepted = chain.commit_at(at, vec![transaction]);
    let committed = chain.committed(chain.height());
    assert_eq!(
        accepted,
        [true],
        "height {} transaction result: {:?}",
        chain.height(),
        committed
            .block()
            .network_execution_output_at(0)
            .map(|(_, row)| row.result()),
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

fn retirement_change(
    chain: &CertifiedTestChain,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) -> ChangeSetV1 {
    let view = chain.state().view();
    let selected = view.world().runtime_selection();
    let mut change = crate::runtime::draft_addition(
        view.world(),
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
    .unwrap();
    let mut published: BTreeMap<_, _> = change
        .publish
        .drain(..)
        .map(|descriptor| (descriptor.id().unwrap(), descriptor))
        .collect();
    for (id, descriptor) in aliases {
        assert!(
            !selected.active.contains(id),
            "the reviewed native owner is unused"
        );
        if view.world().runtime_definitions().get(id).is_none() {
            published.insert(*id, descriptor.clone());
        }
    }
    change.publish = published.into_values().collect();
    change
        .apply(
            selected,
            &PublishedDefinitions(view.world().runtime_definitions()),
        )
        .expect("publishing inactive aliases preserves the independently drafted successor");
    change
}

fn exclusion_transitions(
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) -> Vec<SelectionTransitionV1> {
    aliases
        .keys()
        .flat_map(|id| {
            [
                SelectionTransitionV1::Restrict {
                    definition: *id,
                    restriction: RestrictionKindV1::Disabled,
                },
                SelectionTransitionV1::Deactivate(*id),
            ]
        })
        .collect()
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

fn activate_parent(
    chain: &mut CertifiedTestChain,
    mut change: ChangeSetV1,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    change.transitions.extend(exclusion_transitions(aliases));
    {
        let view = chain.state().view();
        change
            .apply(
                view.world().runtime_selection(),
                &PublishedDefinitions(view.world().runtime_definitions()),
            )
            .expect("inactive exclusions preserve the drafted parent successor");
    }
    let committee: Vec<_> = fixture_keys()
        .into_iter()
        .map(|key| key.public_key().clone())
        .collect();
    let mut record = ChangeSetRecordV1 {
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
                committee: committee_digest(&committee).unwrap(),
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

fn activate_child(
    chain: &mut CertifiedTestChain,
    mut change: ChangeSetV1,
    aliases: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    // Publish each descriptor under its original authority, then activate the service before
    // authorizing the permanent exclusions. Each final schedule has its own threshold and votes.
    child_fixture::publish_descriptors(chain, &mut change, &payer());
    let exclusions = ChangeSetV1 {
        predecessor: change.successor,
        successor: change.successor,
        transitions: exclusion_transitions(aliases),
        publish: Vec::new(),
        ..change.clone()
    };
    activate_child_change(chain, change);
    activate_child_change(chain, exclusions);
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
    crate::query::signer_check::native_signed_transaction_frame_attempt_v1(&signed)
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
            let mut change = retirement_change(&child, &BTreeMap::new());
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
    let mut block = chain
        .state()
        .block(chain.committed(chain.height()).block().header());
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
                "no reviewed private-root scope owner",
            );
            let current =
                child.state().view().world().runtime_selection().bindings[0].implementation;
            let finalize: InstructionBox = RetireRuntimeDefinitionV1 {
                definition: current,
            }
            .into();
            require_refusal(
                &mut child,
                finalize.clone(),
                r#"DefinitionInactive { wire_id: "iroha.runtime.retirement.finalize.v1" }"#,
            );

            // The existing ordinary retirement service provides the wire. Its signed
            // selection still cannot authorize either operation on a private root.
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
                "no reviewed private-root scope owner",
            );
            require_refusal(&mut child, finalize, "no reviewed private-root scope owner");

            let aliases = reviewed_aliases().1.into_iter().take(1).collect();
            let change = retirement_change(&child, &aliases);
            activate_child(&mut child, change, &aliases);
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
        assert!(proof.receipt.last_required.unwrap() < proof.receipt.startup_floor.height);
    }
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
    let (owner, aliases) = reviewed_aliases();
    let mut parent = CertifiedTestChain::start(parent_config(seed_parent_alias)).unwrap();
    let home = crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap();
    let mut config = child_fixture::config_for_root(parent.network_id(), home);
    config.genesis_parameters.push(checkpoint_policy());
    let mut child = CertifiedTestChain::start(config).unwrap();
    let parent_change = retirement_change(&parent, &aliases);
    let child_change = retirement_change(&child, &aliases);
    activate_parent(&mut parent, parent_change, &aliases);
    activate_child(&mut child, child_change, &aliases);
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

    let missing = (*aliases.keys().next().unwrap(), child_root);
    assert!(
        verify_source_candidate(&sources, &parent_cut, &child_cuts, &mut |id, root| {
            Ok(((id, root) != missing).then(|| read(id, root)).flatten())
        })
        .is_err(),
        "one missing child alias must refuse the complete join"
    );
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

    std::fs::write(directory.path().join("handler.rs"), b"substituted").unwrap();
    let refusal =
        verify_source_candidate(&sources, &new_parent_cut, &new_child_cuts, &mut |_, _| {
            panic!("changed source refuses before receipt acquisition")
        })
        .err()
        .expect("the changed source must invalidate the complete join");
    assert!(
        matches!(
            &refusal,
            CandidateError::Sources(source_ownership::Error::Io { path, source })
                if path == "handler.rs" && source.kind() == std::io::ErrorKind::Other
        ),
        "expected the retained file's custody refusal, got {refusal:?}"
    );
}

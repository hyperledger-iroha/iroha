//! Merged-release qualification: actual selected definitions, unanimous support and cutovers.

use std::collections::BTreeMap;

use mv::storage::StorageReadOnly;

use iroha_data_model::{
    NetworkId,
    runtime::lifecycle::{
        ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RuntimeNoticeV1, SupportAttestationV1,
    },
};

use super::*;
use crate::{
    state::{World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
};

fn next(
    time: bool,
    network: NetworkId,
    height: u64,
    previous: &RootSelectionV1,
    published: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) -> ChangeSetV1 {
    if time {
        lifecycle_activation::from_selection(
            release_catalog().unwrap().clone(),
            previous,
            published,
            network,
            height,
            [0x81; 32],
        )
        .unwrap()
    } else {
        ironwood::activation_change_set_for_selection(
            network, height, [0x82; 32], previous, published,
        )
        .unwrap()
    }
}

/// Only the already-approved record is fixture setup. Admission, readiness, block execution,
/// publication and the all-validator activation gate remain the production path.
fn schedule(chain: &CertifiedTestChain, change: ChangeSetV1, time_ms: u64) {
    let committee: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect();
    let notice = RuntimeNoticeV1 {
        blocks: 1,
        ms: 0,
        approval_cushion_ms: 0,
    };
    let view = chain.state().view();
    let id = change_set::admit(
        &change,
        &chain.network_id(),
        chain.height(),
        notice,
        view.world().runtime_selection(),
        &BTreeMap::new(),
        &change_set::PublishedDefinitions(view.world().runtime_definitions()),
    )
    .unwrap();
    drop(view);
    let mut record = ChangeSetRecordV1 {
        support_window_blocks: std::num::NonZeroU64::MIN,
        change_set: change.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: chain.height(),
        approved_ms: 0,
        notice,
        attestations: Vec::new(),
    };
    for key in fixture_keys() {
        let signed = SupportAttestationV1 {
            network: change.network,
            root: change.root,
            change_set: id,
            predecessor: change.predecessor,
            successor: change.successor,
            tested_checkpoint: chain.height(),
            valid_from: chain.height(),
            valid_until: change.effective_height + 1,
            release: [0x83; 32],
            validator: key.public_key().clone(),
        }
        .sign(key.private_key())
        .unwrap();
        change_set::record_attestation(&mut record, signed);
    }
    assert!(change_set::ready(
        &record,
        id,
        change.effective_height,
        time_ms,
        &committee
    ));
    chain.setup_world_at(time_ms, |tx| {
        tx.world.runtime_change_sets.insert(id, record);
    });
}

#[test]
fn merged_both_orders_activate_through_committed_selection_and_unanimous_support() {
    let catalog = release_catalog().unwrap();
    let mut final_selections = Vec::new();
    for time_first in [false, true] {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::default(), 1_000)).unwrap();
        let mut published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let mut previous = catalog.baseline.clone();
        for (step, time) in [time_first, !time_first].into_iter().enumerate() {
            let height = chain.height() + 2;
            let time_ms = 2_000 + step as u64 * 2_000;
            let change = next(time, chain.network_id(), height, &previous, &published);
            let applied = change.apply(&previous, &published).unwrap();
            assert!(catalog.unsupported(&applied.selection).is_none());
            schedule(&chain, change.clone(), time_ms);
            chain.commit_at(time_ms, Vec::new());
            assert_eq!(chain.height(), height - 1);
            assert_eq!(chain.state().view().world().runtime_selection(), &previous);
            chain.commit_at(time_ms + 1_000, Vec::new());
            let view = chain.state().view();
            assert_eq!(view.world().runtime_selection(), &applied.selection);
            assert_eq!(
                view.world()
                    .runtime_change_sets()
                    .get(&change.id().unwrap())
                    .unwrap()
                    .status,
                ChangeSetStatusV1::Activated(height)
            );
            assert_eq!(
                trigger_lifecycle_enabled(view.world().runtime_selection()).unwrap(),
                time || step == 1
            );
            assert_eq!(
                ironwood::enabled(view.world().runtime_selection()),
                !time || step == 1
            );
            for id in &catalog.baseline_definitions {
                assert_eq!(
                    view.world().runtime_definitions().get(id),
                    Some(&catalog.definitions[id]),
                    "published predecessor definitions must remain byte-identical"
                );
            }
            previous = applied.selection;
            published.extend(applied.published);
        }
        final_selections.push(previous);
    }
    assert_eq!(final_selections[0], final_selections[1]);
}

fn supported_pairs_source() -> String {
    let catalog = release_catalog().unwrap();
    let mut builder = catalog.clone();
    let combined = builder
        .lifecycle_successor(&catalog.ironwood.as_ref().unwrap().selection)
        .unwrap();
    // Both lifecycle roots after the release's activation of the anonymous Parliament family,
    // as Taira's bootstrap certificate schedules it: the family's four wires gain their own
    // owner and the lifecycle bundle is replaced under the composed services.
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"lifecycle SDK catalog pins"),
    ));
    let activate = |module: &str, selection: &RootSelectionV1| {
        builder
            .activation(
                module,
                selection,
                &builder.definitions,
                network,
                20,
                [0x73; 32],
            )
            .unwrap()
            .apply(selection, &builder.definitions)
            .unwrap()
            .selection
    };
    // The candidate's keyed and scoped root must retain the combined services and bundle.
    let (_, scoped, _) = catalog::parliament_runtime_enactment::tests::candidate_scoped(catalog);
    assert_eq!(scoped.services_profile, combined.services_profile);
    assert_eq!(scoped.bindings, combined.bindings);
    let parliament = catalog::additions::PARLIAMENT_ANONYMOUS.module;
    let spartan = catalog::additions::KAGEMUSHA_SPARTAN.module;
    let post_lifecycle = activate(parliament, &catalog.lifecycle);
    let post_scoped = activate(parliament, &scoped);
    let post_combined = activate(parliament, &combined);
    let owners = iroha_data_model::runtime::lifecycle_binding_owners;
    assert_eq!(post_scoped.services_profile, post_combined.services_profile);
    assert_eq!(owners(&post_scoped), owners(&post_combined));
    let spartan_scoped = activate(spartan, &post_scoped);
    assert_eq!(
        owners(&spartan_scoped),
        owners(&activate(spartan, &post_combined))
    );
    let spartan_lifecycle = activate(spartan, &post_lifecycle);
    let mut selections = vec![
        catalog.lifecycle.clone(),
        combined,
        post_lifecycle,
        post_scoped,
        spartan_lifecycle,
        spartan_scoped,
    ];
    // Pin both Time families, before and after Parliament. The service transition
    // also rebinds the kernel and its bridge if they were already installed.
    let c10 = catalog::additions::IVM_C10.module;
    let kernel = catalog::additions::RUNTIME_LIFECYCLE.module;
    let bridge = catalog::additions::CONTRACT_LIFECYCLE.module;
    for index in 0..4 {
        let root = &selections[index];
        let registered = activate(c10, root);
        let lifecycle = activate(kernel, root);
        let contract = activate(bridge, &lifecycle);
        let both = activate(kernel, &registered);
        let all = activate(bridge, &both);
        assert_eq!(both, activate(c10, &lifecycle));
        assert_eq!(all, activate(c10, &contract));
        selections.extend([registered, lifecycle, contract, both, all]);
    }
    // Pin the exact cutover bindings, including both Spartan orders. Staging
    // leaves the existing bindings unchanged, as does retirement after drain.
    let migrate = |selection: &RootSelectionV1| {
        use catalog::MigrationStep::{CutOver, Retire, Start};

        let mut current = selection.clone();
        for (height, step) in [(21, Start), (22, CutOver), (23, Retire)] {
            let change = builder
                .migration_step(
                    stock_replay::MIGRATION,
                    step,
                    &current,
                    &builder.definitions,
                    network,
                    height,
                    [0x73; 32],
                )
                .unwrap();
            let next = change
                .apply(&current, &builder.definitions)
                .unwrap()
                .selection;
            assert_eq!(builder.unsupported(&next), None);
            if step != CutOver {
                assert_eq!(current.bindings, next.bindings);
            }
            assert_eq!(owners(&next).unwrap().stock.is_some(), step != Start);
            current = next;
        }
        current
    };
    let mut replay: Vec<_> = selections
        .iter()
        .filter(|selection| owners(selection).unwrap().kernel.is_some())
        .map(migrate)
        .collect();
    assert_eq!(replay.len(), 16);
    let staged_spartan = [&selections[4], &selections[5]].map(|root| activate(kernel, root));
    for (root, staged) in selections[2..4].iter().zip(&staged_spartan) {
        let after = migrate(staged);
        let before = migrate(&activate(kernel, root));
        assert_eq!(after, activate(spartan, &before));
        let spartan_owners = owners(&after).unwrap();
        let ledger = spartan_owners.spartan.unwrap();
        let association = &catalog.spartan_predecessors[&spartan_owners.lifecycle];
        assert_eq!(association.implementation, ledger);
        assert_eq!(catalog.spartan_composition(&ledger), Some(association));
        replay.push(after);
    }
    selections.extend(replay);
    selections.extend(staged_spartan);
    // Preserve the installed Taira root, then reproduce each separately
    // governed combination using only definitions published along that path.
    let (network, selected, published) = ironwood::parliament_with_signing_keys();
    let reads = catalog::additions::RESTRICTED_DATASPACE_READ.module;
    let referenda = catalog::additions::CITIZEN_REFERENDA_KEYLESS.module;
    let polls = catalog::additions::APPLICATION_POLLS.module;
    for modules in [
        &[][..],
        &[reads],
        &[referenda],
        &[reads, referenda],
        &[polls],
        &[reads, polls],
        &[referenda, polls],
        &[reads, referenda, polls],
    ] {
        let mut previous = selected.clone();
        let mut known = published.clone();
        for (height, &module) in (19_000_u64..).zip(modules) {
            let applied = catalog
                .activation(module, &previous, &known, network, height, [0x73; 32])
                .unwrap()
                .apply(&previous, &known)
                .unwrap();
            known.extend(applied.published);
            previous = applied.selection;
        }
        let applied = next(false, network, 20_100, &previous, &known)
            .apply(&previous, &known)
            .unwrap();
        known.extend(applied.published);
        applied.selection.check_closure(&known).unwrap();
        let selected_owners = owners(&applied.selection).unwrap();
        assert!(selected_owners.signing_key.is_some());
        assert_eq!(
            selected_owners.restricted_read.is_some(),
            modules.contains(&reads)
        );
        assert_eq!(
            selected_owners.citizen_referenda.is_some(),
            modules.contains(&referenda)
        );
        assert_eq!(
            selected_owners.application_polls.is_some(),
            modules.contains(&polls)
        );
        selections.push(applied.selection);
    }
    let mut source = String::from(
        "// Generated from the release catalog by regenerate_merged_lifecycle_supported_pairs.\n\
         // Services, native lifecycle implementation and Norito hash of all ordered bindings.\n\
         type LifecyclePair = ([u8; 32], [u8; 32], [u8; 32]);\n\
         #[rustfmt::skip]\n\
         const SUPPORTED_LIFECYCLE_PAIRS: &[LifecyclePair] = &[\n",
    );
    for selection in &selections {
        selection.check_closure(&catalog.definitions).unwrap();
        assert!(catalog.supports_lifecycle_bindings(selection));
        let native = selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == "iroha.set_parameter")
            .unwrap()
            .implementation;
        let bindings = iroha_crypto::HashOf::try_new(&selection.bindings).unwrap();
        source.push_str(&format!(
            "    ({:?}, {:?}, {:?}),\n",
            selection.services_profile.0,
            native.0,
            bindings.as_ref(),
        ));
    }
    source.push_str("];\n");
    source
}

const PAIRS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../python/iroha_python/iroha_python_rs/src/scheduled_lifecycle_supported_pairs.rs"
);

#[test]
fn merged_sdk_pairs_are_exact_compiled_catalog_identities() {
    assert_eq!(
        std::fs::read_to_string(PAIRS).unwrap(),
        supported_pairs_source()
    );
}

#[test]
#[ignore = "explicit maintenance capture of supported merged SDK identity pairs"]
fn regenerate_merged_lifecycle_supported_pairs() {
    std::fs::write(PAIRS, supported_pairs_source()).unwrap();
}

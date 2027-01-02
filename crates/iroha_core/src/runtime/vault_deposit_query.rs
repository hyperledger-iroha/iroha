//! Governed, read-only receipt and own global balance for an authorized root.
//! The self-balance capability also covers initial binding without a receipt.
//! Publishing a descriptor does not reserve the name. Selecting it does.
use std::collections::{BTreeMap, BTreeSet};

use super::{CatalogError, ReleaseCatalog, catalog::addition_digest, release_catalog};
use crate::executor::signed_vault_deposit::INPUT;
use iroha_data_model::{
    NetworkId,
    runtime::{
        definition::{
            DefinitionDescriptorV1 as Descriptor, DefinitionId, DefinitionLookup, EntrypointV1,
            ImplementationCodeV1, ImplementationDescriptorV1, ResourceLimitsV1, RootSelectionV1,
        },
        lifecycle::{ChangeSetV1, RootScopeV1, SelectionTransitionV1},
    },
};

/// Release label for the archived receipt predicate, Blob encoding and host dispatch.
pub(crate) const MODULE: &str = "iroha.runtime.signed_vault_deposit.v1";

fn fail(reason: String) -> CatalogError {
    CatalogError::Addition {
        module: MODULE.into(),
        reason,
    }
}

/// The tables among `reads` that Ironwood (private payments) defines anew, as baseline
/// definition and Ironwood definition, with the services profiles whose native owners use the
/// new one. A selection installs one definition of each table, and every implementation has to
/// name exactly that one.
fn ironwood_reads(
    catalog: &ReleaseCatalog,
    reads: &[DefinitionId],
) -> (
    BTreeMap<DefinitionId, DefinitionId>,
    BTreeSet<(DefinitionId, DefinitionId)>,
) {
    let successors: BTreeMap<_, _> = catalog
        .ironwood
        .iter()
        .flat_map(|ironwood| &ironwood.world_storage)
        .filter_map(|(field, successor)| Some((*catalog.world_storage.get(field)?, *successor)))
        .filter(|(original, _)| reads.contains(original))
        .collect();
    let used = catalog
        .definitions
        .values()
        .filter_map(|descriptor| match descriptor {
            Descriptor::Implementation(owner) => Some(owner),
            _ => None,
        })
        .flat_map(|owner| {
            [&owner.reads, &owner.writes, &owner.scans]
                .into_iter()
                .flat_map(|tables| tables.iter())
                .filter(|table| successors.values().any(|successor| successor == *table))
                .map(move |table| (owner.services_profile, *table))
        })
        .collect();
    (successors, used)
}

/// Compile after all historical selections and service profiles have been built.
pub(super) fn compile(catalog: &mut ReleaseCatalog) -> Result<(), CatalogError> {
    let profiles: Vec<_> = catalog
        .definitions
        .iter()
        .filter_map(|(id, descriptor)| {
            matches!(descriptor, Descriptor::ServicesProfile(_)).then_some(*id)
        })
        .collect();
    // The dispatcher supplies the executed transfer and resolved contract subject.
    // resolve_asset_balance_scope may inspect these tables, including on rejection.
    // The balance syscall can distinguish an absent global holding from
    // a missing subject. Host query validation consults executor policy.
    // FindAssetById also projects retail balances, including policy, enrollment
    // and protected reserves. These are reads even when the result is absent.
    let reads = [
        "world.accounts",
        "world.assets",
        "world.asset_definitions",
        "world.asset_definition_direct_homes",
        "world.axt_asset_incarnations",
        "world.executor",
        "world.parameters",
        "world.smart_contract_state",
        "world.privacy_commitments",
    ]
    .map(|field| {
        catalog
            .world_storage
            .get(field)
            .copied()
            .ok_or_else(|| fail(format!("missing {field}")))
    })
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let (successors, used) = ironwood_reads(catalog, &reads);
    for services_profile in profiles {
        let mut reads: Vec<_> = reads
            .iter()
            .map(|table| {
                successors
                    .get(table)
                    .filter(|successor| used.contains(&(services_profile, **successor)))
                    .copied()
                    .unwrap_or(*table)
            })
            .collect();
        reads.sort_unstable();
        let id = catalog.publish(Descriptor::Implementation(ImplementationDescriptorV1 {
            entrypoint: EntrypointV1::Query(INPUT.into()),
            code: ImplementationCodeV1::Native {
                module: MODULE.into(),
                reference_closure: addition_digest(
                    MODULE,
                    &[
                        b"implementation",
                        b"authenticated-root-own-global-balance-v1",
                    ],
                ),
            },
            reads: reads.into(),
            writes: Default::default(),
            scans: Default::default(),
            events: Default::default(),
            permissions: Default::default(),
            parameters: Default::default(),
            invokes: Default::default(),
            host_profile: None,
            services_profile,
            limits: ResourceLimitsV1 {
                max_gas: u64::MAX,
                max_effects: 1,
                max_call_depth: 1,
            },
        }))?;
        catalog.vault_deposit_queries.insert(services_profile, id);
    }
    let queries = catalog.vault_deposit_queries.clone();
    catalog.carry_across_services(&queries);
    Ok(())
}

/// Draft an ordinary root change set. Scope binding and scheduling use the
/// existing runtime path. The query changes neither wire IDs nor host profiles.
pub(super) fn activation(
    catalog: &ReleaseCatalog,
    current: &RootSelectionV1,
    published: &impl DefinitionLookup,
    network: NetworkId,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, CatalogError> {
    let id = *catalog
        .vault_deposit_queries
        .get(&current.services_profile)
        .ok_or(CatalogError::UnsupportedServices(current.services_profile))?;
    if current.active.binary_search(&id).is_ok() {
        return Err(fail(format!("{INPUT} is already selected")));
    }
    let mut successor = current.clone();
    successor.active.push(id);
    successor.active.sort_unstable();
    let change = ChangeSetV1 {
        network,
        root: RootScopeV1::Universal,
        predecessor: current.id()?,
        successor: successor.id()?,
        effective_height,
        publish: if published.definition(&id).is_none() {
            vec![catalog.definitions[&id].clone()]
        } else {
            Vec::new()
        },
        transitions: vec![SelectionTransitionV1::Activate(id)],
        qualification,
    };
    change
        .apply(current, published)
        .map_err(|error| fail(error.to_string()))?;
    Ok(change)
}

fn selected(catalog: &ReleaseCatalog, selection: &RootSelectionV1) -> bool {
    catalog
        .vault_deposit_queries
        .get(&selection.services_profile)
        .is_some_and(|id| selection.active.binary_search(id).is_ok())
}

/// A supported successor may stop the query, but must keep the name reserved.
pub(super) fn preserves_reservation(
    catalog: &ReleaseCatalog,
    previous: &RootSelectionV1,
    next: &RootSelectionV1,
) -> bool {
    !selected(catalog, previous) || selected(catalog, next)
}

/// A submitted change can be constructed without using the named draft API.
/// Check the exact installation again when this release evaluates support
/// and when it executes the scheduled change. Historical changes without
/// this query keep their existing behavior.
pub(super) fn validate_transition(
    catalog: &ReleaseCatalog,
    change: &ChangeSetV1,
    previous: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<(), &'static str> {
    if !preserves_reservation(catalog, previous, next) {
        return Err("signed vault deposit query cannot revert to configured input");
    }
    if selected(catalog, previous) || !selected(catalog, next) {
        return Ok(());
    }
    if !iroha_data_model::runtime::taira_parliament_bootstrap::is_taira_2536_parliament_deployment(
        &super::sorafs_repair::TAIRA_CHAIN.into(),
        change.network,
    ) {
        return Ok(());
    }
    // ChangeSetV1::apply already checked the exact encoded identities of
    // both arguments. Do not re-encode and turn a local failure into a lapse.
    validate_installation(catalog, previous, change)
}

/// Exact Taira predecessors. The first is certified at 3720. The second
/// is the keyless root. The third is that root after the one owner-authorized
/// SoraFS repair, which cannot follow this query. The live root still has
/// to match and the query requires its own governed approval.
pub(super) fn validate_installation(
    catalog: &ReleaseCatalog,
    previous: &RootSelectionV1,
    change: &ChangeSetV1,
) -> Result<(), &'static str> {
    const KEYS: [u8; 32] = [
        0x4a, 0xd0, 0xce, 0xf2, 0x1e, 0x53, 0xe8, 0x15, 0xa7, 0x62, 0xb3, 0x40, 0xc1, 0x3f, 0x6e,
        0x2a, 0xd1, 0x23, 0xf6, 0xd7, 0x9e, 0x6f, 0xfb, 0xa8, 0x08, 0x76, 0x33, 0x4d, 0xe1, 0xda,
        0x07, 0x7f,
    ];
    const KEYLESS: [u8; 32] = [
        0xe2, 0x99, 0x12, 0xb9, 0x14, 0xa8, 0x0f, 0x6a, 0xe1, 0xf9, 0xbd, 0x12, 0x82, 0x4e, 0x1d,
        0xdf, 0x63, 0x39, 0x81, 0x98, 0xc6, 0x95, 0x66, 0x21, 0xb3, 0xca, 0x9c, 0xa1, 0xa1, 0x2f,
        0x45, 0xbf,
    ];
    let after = match change.predecessor.0 {
        KEYS => 3720,
        KEYLESS => 15000,
        super::sorafs_repair::SUCCESSOR_2536 => 19_000,
        _ => return Err("unexpected Taira predecessor for signed vault deposit"),
    };
    let id = catalog
        .vault_deposit_queries
        .get(&previous.services_profile)
        .ok_or("missing signed vault deposit profile")?;
    if change.root != RootScopeV1::Universal
        || change.effective_height <= after
        || !matches!(change.transitions.as_slice(), [SelectionTransitionV1::Activate(active)] if active == id)
        || !(change.publish.is_empty()
            || matches!(change.publish.as_slice(), [descriptor] if Some(descriptor) == catalog.definitions.get(id)))
    {
        return Err("Taira signed vault deposit requires its exact standalone change");
    }
    Ok(())
}

/// Access to the named input for an execution at this committed selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Historical registry semantics.
    Legacy,
    /// Receipt only, conditioned on the dispatcher and host frame checks.
    Enabled,
    /// Fail closed, including when runtime support cannot be established.
    Restricted,
}

pub(crate) fn access(selection: &RootSelectionV1, height: u64) -> Access {
    let Ok(catalog) = release_catalog() else {
        return Access::Restricted;
    };
    let Some(id) = catalog
        .vault_deposit_queries
        .get(&selection.services_profile)
    else {
        return Access::Restricted;
    };
    if selection.active.binary_search(id).is_err() {
        return Access::Legacy;
    }
    if super::blocking_restriction(selection, id, height).is_some() {
        return Access::Restricted;
    }
    Access::Enabled
}

/// Submitted changes that a proposer can assemble without the draft API: each root with the
/// change that starts from it and whether this release may execute it.
#[cfg(test)]
pub(super) fn submitted_changes_for_testing(
    network: NetworkId,
    effective_height: u64,
) -> [(RootSelectionV1, ChangeSetV1, bool); 3] {
    use iroha_data_model::runtime::lifecycle::RestrictionKindV1;

    let catalog = release_catalog().unwrap();
    let base = catalog.baseline.clone();
    let id = catalog.vault_deposit_queries[&base.services_profile];
    let published = crate::runtime::founded_definitions().unwrap();
    let addition = activation(
        catalog,
        &base,
        &super::change_set::PublishedDefinitions(&published.view()),
        network,
        effective_height,
        [0x76; 32],
    )
    .unwrap();
    let mut on_2536 = addition.clone();
    on_2536.network = "hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5"
        .parse()
        .unwrap();
    let mut selected = base.clone();
    selected.active.push(id);
    selected.active.sort_unstable();
    let removal = ChangeSetV1 {
        predecessor: addition.successor,
        successor: addition.predecessor,
        publish: Vec::new(),
        transitions: vec![
            SelectionTransitionV1::Restrict {
                definition: id,
                restriction: RestrictionKindV1::Disabled,
            },
            SelectionTransitionV1::Deactivate(id),
        ],
        ..addition.clone()
    };
    [
        (base.clone(), addition, true),
        (base, on_2536, false),
        (selected, removal, false),
    ]
}

/// Install the root a submitted change starts from, with every definition it relies on.
#[cfg(test)]
pub(super) fn install_root_for_testing(world: &crate::state::World, root: &RootSelectionV1) {
    use mv::storage::StorageReadOnly as _;

    let catalog = release_catalog().unwrap();
    let mut definitions = world.runtime_definitions.block();
    for id in &root.active {
        if definitions.get(id).is_none() {
            definitions.insert(*id, catalog.definitions[id].clone());
        }
    }
    definitions.commit();
    let mut selection = world.runtime_selection.block();
    *selection.get_mut() = root.clone();
    selection.commit();
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"deposit fixture",
        )))
    }

    fn taira_2536() -> NetworkId {
        "hash:2536F59628AD89451C8B54A43AD37D59C7A002381D38041A682624624FFAEE5B#21F5"
            .parse()
            .unwrap()
    }

    #[test]
    fn taira_2536_is_refused_when_drafted_and_when_submitted_directly() {
        let catalog = release_catalog().unwrap();
        let base = &catalog.baseline;
        let draft =
            |network| catalog.activation(MODULE, base, &catalog.definitions, network, 12, [1; 32]);
        assert!(draft(taira_2536()).is_err());
        // A proposer can assemble the same change without the draft API.
        let mut change = draft(network()).unwrap();
        change.network = taira_2536();
        let next = change.apply(base, &catalog.definitions).unwrap().selection;
        assert!(validate_transition(catalog, &change, base, &next).is_err());
        change.network = network();
        assert_eq!(validate_transition(catalog, &change, base, &next), Ok(()));
        // Nothing may drop the query again, on any network.
        assert!(validate_transition(catalog, &change, &next, base).is_err());
        assert_eq!(validate_transition(catalog, &change, &next, &next), Ok(()));
    }

    #[test]
    fn taira_2536_vault_deposit_rejects_out_of_order_drafts() {
        use crate::runtime::catalog::additions::{ACCOUNT_SIGNING_KEYS, PARLIAMENT_ANONYMOUS};
        let c = release_catalog().unwrap();
        let base = &c.baseline;
        let draft = |root: &RootSelectionV1, module: &str, height: u64| {
            c.activation(module, root, &c.definitions, taira_2536(), height, [1; 32])
        };
        assert!(draft(base, MODULE, 15001).is_err());
        // The installed release also permits signing keys without Parliament.
        // That independent path cannot authorize this query.
        let direct = draft(base, ACCOUNT_SIGNING_KEYS.module, 3720)
            .unwrap()
            .apply(base, &c.definitions)
            .unwrap()
            .selection;
        assert!(draft(&direct, MODULE, 15001).is_err());
        let parliament = draft(base, PARLIAMENT_ANONYMOUS.module, 2291)
            .unwrap()
            .apply(base, &c.definitions)
            .unwrap()
            .selection;
        assert!(draft(&parliament, MODULE, 15001).is_err());
        let keys = draft(&parliament, ACCOUNT_SIGNING_KEYS.module, 3720)
            .unwrap()
            .apply(&parliament, &c.definitions)
            .unwrap()
            .selection;
        assert!(draft(&keys, MODULE, 3720).is_err());
        let next = draft(&keys, MODULE, 15001)
            .unwrap()
            .apply(&keys, &c.definitions)
            .unwrap()
            .selection;
        assert_eq!(access(&next, 15001), Access::Enabled);
        assert!(draft(&next, MODULE, 15002).is_err());
        use crate::runtime::catalog::additions::{CITIZEN_REFERENDA, CITIZEN_REFERENDA_KEYLESS};
        let with_referenda = |module| {
            draft(&keys, module, 15000)
                .unwrap()
                .apply(&keys, &c.definitions)
                .unwrap()
                .selection
        };
        let keyless = with_referenda(CITIZEN_REFERENDA_KEYLESS.module);
        let ordinary = with_referenda(CITIZEN_REFERENDA.module);
        assert_eq!(ordinary.installed_storage, keyless.installed_storage);
        assert!(draft(&ordinary, MODULE, 15001).is_err());
        assert!(draft(&keyless, MODULE, 15000).is_err());
        let selected = draft(&keyless, MODULE, 15001)
            .unwrap()
            .apply(&keyless, &c.definitions)
            .unwrap()
            .selection;
        assert_eq!(access(&selected, 15001), Access::Enabled);
        assert_eq!(selected.installed_storage, keyless.installed_storage);
        assert_eq!(selected.bindings, keyless.bindings);
        assert_eq!(c.unsupported(&selected), None);
        let mut corrupted = keys;
        corrupted.bindings.pop();
        assert!(draft(&corrupted, MODULE, 15001).is_err());
    }

    #[test]
    fn taira_2536_refuses_the_signed_vault_deposit_after_ironwood() {
        use crate::runtime::{catalog::additions::ACCOUNT_SIGNING_KEYS, ironwood};

        let c = release_catalog().unwrap();
        let (_, keys, mut published) = ironwood::parliament_with_signing_keys();
        let proposal = ironwood::activation_change_set_for_selection(
            taira_2536(),
            4000,
            [2; 32],
            &keys,
            &published,
        )
        .unwrap();
        let applied = proposal.apply(&keys, &published).unwrap();
        published.extend(applied.published);
        let root = applied.selection;
        root.check_closure(&published).unwrap();
        assert!(c.supports_lifecycle_bindings(&root));
        let [wire] = ACCOUNT_SIGNING_KEYS.instructions else {
            panic!("one signing-key wire expected");
        };
        let before = keys.bindings.iter().find(|b| b.wire_id == *wire).unwrap();
        let after = root.bindings.iter().find(|b| b.wire_id == *wire).unwrap();
        assert_ne!(before.interface, after.interface);
        assert_ne!(before.implementation, after.implementation);

        // The query reads the tables that Ironwood defined anew, so its closure is complete.
        // Only the fixed order of Taira 2536 refuses it there.
        assert!(
            c.activation(MODULE, &root, &published, taira_2536(), 16000, [3; 32])
                .is_err()
        );
        let direct = activation(c, &root, &published, taira_2536(), 16000, [3; 32]).unwrap();
        let next = direct.apply(&root, &published).unwrap().selection;
        assert_eq!(access(&next, 16000), Access::Enabled);

        // Exercise the independent Taira guard on the proposed pair.
        // Exercise the independent Taira guard on the proposed pair only.
        // No successful application or valid successor is assumed here.
        assert_eq!(next.bindings, root.bindings);
        assert_eq!(next.installed_storage, root.installed_storage);
        assert_eq!(
            validate_transition(c, &direct, &root, &next),
            Err("unexpected Taira predecessor for signed vault deposit")
        );
    }

    #[test]
    fn signed_vault_deposit_validates_submitted_changes_independently_of_drafting() {
        use crate::runtime::catalog::additions::{
            ACCOUNT_SIGNING_KEYS, CITIZEN_REFERENDA, CITIZEN_REFERENDA_KEYLESS,
            PARLIAMENT_ANONYMOUS,
        };
        let c = release_catalog().unwrap();
        let definitions = &c.definitions;
        let advance = |root: &RootSelectionV1, module: &str, height| {
            c.activation(module, root, definitions, taira_2536(), height, [1; 32])
                .unwrap()
                .apply(root, definitions)
                .unwrap()
                .selection
        };
        let parliament = advance(&c.baseline, PARLIAMENT_ANONYMOUS.module, 2291);
        let keys = advance(&parliament, ACCOUNT_SIGNING_KEYS.module, 3720);
        let keyless = advance(&keys, CITIZEN_REFERENDA_KEYLESS.module, 15000);
        let plain = advance(&keys, CITIZEN_REFERENDA.module, 15000);
        let c10 = advance(
            &keys,
            crate::runtime::catalog::additions::IVM_C10.module,
            4000,
        );
        assert_ne!(c10.services_profile, keys.services_profile);
        assert!(
            c.activation(MODULE, &c10, definitions, taira_2536(), 16000, [1; 32])
                .is_err()
        );
        // Construct directly, without the named catalog draft policy.
        for (root, allowed) in [
            (&c.baseline, false),
            (&parliament, false),
            (&keys, true),
            (&keyless, true),
            (&plain, false),
            (&c10, false),
        ] {
            let mut change =
                activation(c, root, definitions, taira_2536(), 16000, [1; 32]).unwrap();
            let next = change.apply(root, definitions).unwrap().selection;
            assert_eq!(
                validate_transition(c, &change, root, &next).is_ok(),
                allowed
            );
            assert!(validate_transition(c, &change, &next, root).is_err());
            let query = c.vault_deposit_queries[&root.services_profile];
            change.publish.push(definitions[&query].clone());
            assert_eq!(
                validate_transition(c, &change, root, &next).is_ok(),
                allowed
            );
            change.publish.push(definitions[&query].clone());
            assert!(validate_transition(c, &change, root, &next).is_err());
            change.publish.clear();
            change
                .transitions
                .push(SelectionTransitionV1::Activate(query));
            assert!(validate_transition(c, &change, root, &next).is_err());
        }
    }

    /// Start at the signed founding selection. Bind both historical public
    /// activation roots, then reproduce the proposed keyless selection. Only
    /// the first two stages have certified activation events.
    #[test]
    fn signed_vault_deposit_rehearses_published_keyless_successor() {
        use crate::runtime::catalog::additions::{
            ACCOUNT_SIGNING_KEYS, CITIZEN_REFERENDA_KEYLESS, PARLIAMENT_ANONYMOUS,
        };
        let c = release_catalog().unwrap();
        let mut current = c.baseline.clone();
        assert_eq!(
            hex::encode(current.id().unwrap().0),
            "65da3500a8b7d850c0f6b302c592c29ae86e731cd244356bbacf5261539af291"
        );
        let mut published: std::collections::BTreeMap<_, _> = c
            .baseline_definitions
            .iter()
            .map(|id| (*id, c.definitions[id].clone()))
            .collect();
        for (height, module, expected) in [
            (
                2291,
                PARLIAMENT_ANONYMOUS.module,
                "e908d52f269631a7d086f6f12cc75491be9858d2b04931e3edd6f19a9d11a269",
            ),
            (
                3720,
                ACCOUNT_SIGNING_KEYS.module,
                "4ad0cef21e53e815a762b340c13f6e2ad123f6d79e6ffba80876334de1da077f",
            ),
            (
                15000,
                CITIZEN_REFERENDA_KEYLESS.module,
                "e29912b914a80f6ae1f9bd12824e1ddf63398198c6956621b3ca9ca1a12f45bf",
            ),
        ] {
            let change = c
                .activation(module, &current, &published, taira_2536(), height, [1; 32])
                .unwrap();
            let applied = change.apply(&current, &published).unwrap();
            validate_transition(c, &change, &current, &applied.selection).unwrap();
            published.extend(applied.published);
            current = applied.selection;
            current.check_closure(&published).unwrap();
            assert_eq!(hex::encode(current.id().unwrap().0), expected);
            assert_eq!(access(&current, height), Access::Legacy);
            if height >= 3720 {
                let query = c
                    .activation(
                        MODULE,
                        &current,
                        &published,
                        taira_2536(),
                        height + 1,
                        [2; 32],
                    )
                    .unwrap();
                let next = query.apply(&current, &published).unwrap();
                validate_transition(c, &query, &current, &next.selection).unwrap();
                assert_eq!(next.selection.installed_storage, current.installed_storage);
                assert_eq!(next.selection.bindings, current.bindings);
                let schema = iroha_data_model::sumeragi_finality::world_state_selection_schema_v1(
                    &next.selection,
                )
                .unwrap();
                assert!(
                    iroha_data_model::sumeragi_finality::native_world_schema_family_v1()
                        .contains(&schema)
                );
                assert_eq!(access(&next.selection, height + 1), Access::Enabled);
            }
        }
    }

    /// The public order is keyless referenda, the one SoraFS repair, then this query.
    /// The repair binds the keyless root, so the reverse order must stay impossible.
    #[test]
    fn taira_2536_vault_deposit_follows_only_the_exact_sorafs_repair() {
        use crate::runtime::{
            catalog::additions::{CITIZEN_REFERENDA_KEYLESS, IVM_C10},
            ironwood, sorafs_repair,
        };
        let c = release_catalog().unwrap();
        let network = taira_2536();
        let (_, keys, mut published) = ironwood::parliament_with_signing_keys();
        let referendum = c
            .activation(
                CITIZEN_REFERENDA_KEYLESS.module,
                &keys,
                &published,
                network,
                19_000,
                [1; 32],
            )
            .unwrap()
            .apply(&keys, &published)
            .unwrap();
        published.extend(referendum.published);
        let keyless = referendum.selection;
        assert_eq!(keyless.id().unwrap().0, sorafs_repair::PREDECESSOR_2536);

        // Take the live path: the repair drafted over the published definitions.
        let before_repair = published.clone();
        let repair = c
            .sorafs_repair_activation(&keyless, &published, network, 19_950, [2; 32])
            .unwrap()
            .apply(&keyless, &published)
            .unwrap();
        published.extend(repair.published);
        let repaired = repair.selection;
        assert_eq!(
            hex::encode(repaired.id().unwrap().0),
            hex::encode(sorafs_repair::SUCCESSOR_2536)
        );
        // The release rebuilds the same root whatever the height or qualification.
        for (height, qualification) in [(19_001, [7; 32]), (60_000, [8; 32])] {
            assert_eq!(
                c.repaired_2536_selection(&keyless, network, height, qualification)
                    .unwrap(),
                repaired
            );
        }

        let change = c
            .activation(MODULE, &repaired, &published, network, 22_000, [3; 32])
            .unwrap();
        let applied = change.apply(&repaired, &published).unwrap();
        let next = applied.selection;
        validate_transition(c, &change, &repaired, &next).unwrap();
        published.extend(applied.published);
        next.check_closure(&published).unwrap();
        assert_eq!(c.unsupported(&next), None);
        assert_eq!(access(&repaired, 22_000), Access::Legacy);
        assert_eq!(access(&next, 22_000), Access::Enabled);
        // Only the query is new. The repair's kernel, handler and bindings remain.
        assert_eq!(next.kernel, repaired.kernel);
        assert_eq!(next.bindings, repaired.bindings);
        assert_eq!(next.installed_storage, repaired.installed_storage);
        assert_eq!(next.services_profile, repaired.services_profile);
        assert_eq!(next.active.len(), repaired.active.len() + 1);
        let schema =
            iroha_data_model::sumeragi_finality::world_state_selection_schema_v1(&next).unwrap();
        assert!(
            iroha_data_model::sumeragi_finality::native_world_schema_family_v1().contains(&schema)
        );

        // Uranai's two upgrades are separate. The vault needs the exact
        // repair successor and must remain selected when polls are added.
        let polls = crate::runtime::catalog::additions::APPLICATION_POLLS.module;
        let premature = c
            .activation(polls, &repaired, &published, network, 21_000, [4; 32])
            .unwrap()
            .apply(&repaired, &published)
            .unwrap();
        assert!(
            c.activation(
                MODULE,
                &premature.selection,
                &published,
                network,
                22_000,
                [3; 32]
            )
            .is_err()
        );
        let ballot = c
            .activation(polls, &next, &published, network, 23_000, [4; 32])
            .unwrap();
        let combined = ballot.apply(&next, &published).unwrap();
        validate_transition(c, &ballot, &next, &combined.selection).unwrap();
        let mut available = published.clone();
        available.extend(combined.published);
        let voting = combined.selection;
        voting.check_closure(&available).unwrap();
        assert_eq!(c.unsupported(&voting), None);
        assert_eq!(access(&voting, 23_000), Access::Enabled);
        assert_eq!(voting.kernel, next.kernel);
        assert_eq!(voting.services_profile, next.services_profile);
        assert_eq!(voting.installed_storage, next.installed_storage);
        assert!(crate::runtime::application_polls_enabled(&voting).unwrap());
        assert!(crate::runtime::parliament_anonymous_installed(&voting).unwrap());

        // The query cannot take effect at or before the root it follows.
        let early = activation(c, &repaired, &published, network, 19_000, [3; 32]).unwrap();
        let early_next = early.apply(&repaired, &published).unwrap().selection;
        assert!(validate_transition(c, &early, &repaired, &early_next).is_err());

        // Refuse a repaired root that differs in any part, or has moved on.
        let mut missing_wire = repaired.clone();
        missing_wire.bindings.pop();
        let mut old_kernel = repaired.clone();
        old_kernel.kernel = keyless.kernel;
        let moved = c
            .activation(
                IVM_C10.module,
                &repaired,
                &c.definitions,
                network,
                21_000,
                [4; 32],
            )
            .ok()
            .map(|change| change.apply(&repaired, &c.definitions).unwrap().selection);
        for root in [Some(missing_wire), Some(old_kernel), moved]
            .into_iter()
            .flatten()
        {
            assert!(
                c.activation(MODULE, &root, &c.definitions, network, 22_000, [3; 32])
                    .is_err()
            );
        }

        // Installing the query first ends the repair's authority for good.
        let first = c
            .activation(MODULE, &keyless, &before_repair, network, 19_950, [5; 32])
            .unwrap()
            .apply(&keyless, &before_repair)
            .unwrap()
            .selection;
        assert!(
            c.sorafs_repair_activation(&first, &before_repair, network, 19_951, [6; 32])
                .is_err()
        );
    }

    /// Read-only rehearsal against an operator export. Uses the public network ID,
    /// never a live qualification, and returns no submittable payload.
    #[test]
    #[ignore = "requires the external operator upgrade list"]
    fn rehearse_wallet_additions_on_observed_selection() {
        use crate::runtime::catalog::additions::{ACCOUNT_SIGNING_KEYS, PARLIAMENT_ANONYMOUS};
        let file = std::env::var_os("URANAI_OPERATOR_UPGRADES").expect("operator upgrade list");
        let bytes = std::fs::read(file).unwrap();
        let list: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
        let selection: RootSelectionV1 =
            norito::json::from_value(list.get("selection").unwrap().clone()).unwrap();
        let id = list.get("selection_id_hex").unwrap().as_str().unwrap();
        assert_eq!(hex::encode(selection.id().unwrap().0), id);
        let catalog = release_catalog().unwrap();

        assert_eq!(
            selection.id().unwrap(),
            catalog.baseline_id,
            "different founding selection"
        );
        assert_eq!(selection, catalog.baseline);
        let mut published: std::collections::BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        selection.check_closure(&published).unwrap();
        assert_eq!(catalog.unsupported(&selection), None);
        assert_eq!(access(&selection, 2291), Access::Legacy);
        let mut advance = |current: &RootSelectionV1, module: &str, height: u64| {
            let change = catalog
                .activation(module, current, &published, taira_2536(), height, [1; 32])
                .unwrap();
            let applied = change.apply(current, &published).unwrap();
            assert!(!applied.published.is_empty());
            published.extend(applied.published);
            let next = applied.selection;
            next.check_closure(&published).unwrap();
            assert_eq!(catalog.unsupported(&next), None);
            assert!(preserves_reservation(catalog, current, &next));
            next
        };
        let parliament = advance(&selection, PARLIAMENT_ANONYMOUS.module, 2291);
        assert_eq!(access(&parliament, 2291), Access::Legacy);
        assert_ne!(parliament.services_profile, selection.services_profile);
        assert_eq!(
            parliament.installed_storage.len(),
            selection.installed_storage.len() + 5
        );
        let keys = advance(&parliament, ACCOUNT_SIGNING_KEYS.module, 3720);
        let next = advance(&keys, MODULE, 15000);
        assert_eq!(access(&keys, 3720), Access::Legacy);
        assert_eq!(access(&next, 15000), Access::Enabled);
        assert_eq!(keys.bindings.len(), parliament.bindings.len() + 1);
        assert_eq!(next.restrictions, parliament.restrictions);
        assert_eq!(
            keys.installed_storage.len(),
            parliament.installed_storage.len() + 2
        );
        assert_eq!(next.active.len(), keys.active.len() + 1);
        assert_eq!(keys.bindings, next.bindings);
        assert_eq!(keys.installed_storage, next.installed_storage);
        assert_eq!(parliament.services_profile, next.services_profile);
        for binding in &parliament.bindings {
            assert!(next.bindings.contains(binding));
        }
        let signing = next
            .bindings
            .iter()
            .find(|b| b.wire_id == "iroha.account.signing_key.set.v1")
            .unwrap();
        assert_eq!(
            catalog.native_module(&signing.implementation),
            Some(ACCOUNT_SIGNING_KEYS.module)
        );
        for (name, root) in [
            ("B", &selection),
            ("B+P", &parliament),
            ("B+P+K", &keys),
            ("B+P+K+query", &next),
        ] {
            if std::env::var_os("URANAI_PRINT_REHEARSAL_ROOTS").is_some() {
                let query = catalog.vault_deposit_queries[&root.services_profile];
                eprintln!(
                    "candidate-root {name} {} {} {}",
                    hex::encode(root.id().unwrap().0),
                    hex::encode(query.0),
                    norito::json::to_json(root).unwrap()
                );
            }
            let schema =
                iroha_data_model::sumeragi_finality::world_state_selection_schema_v1(root).unwrap();
            assert!(
                iroha_data_model::sumeragi_finality::native_world_schema_family_v1()
                    .contains(&schema)
            );
            let bytes: &[u8; 32] = schema.as_ref();
            eprintln!(
                "rehearsal {name} storage={} bindings={} schema={}",
                root.installed_storage.len(),
                root.bindings.len(),
                hex::encode(bytes)
            );
        }
    }

    #[test]
    fn signed_vault_deposit_requires_exact_selected_query_and_keeps_historical_roots() {
        let catalog = release_catalog().unwrap();
        assert_ne!(
            catalog.vault_deposit_queries[&catalog.baseline.services_profile],
            catalog.vault_deposit_queries[&catalog.lifecycle.services_profile]
        );
        for previous in [&catalog.baseline, &catalog.lifecycle] {
            let id = catalog.vault_deposit_queries[&previous.services_profile];
            assert!(!catalog.baseline_definitions.contains(&id));
            assert_eq!(access(previous, u64::MAX), Access::Legacy);
            let mut old_release = catalog.clone();
            old_release.definitions.remove(&id).unwrap();
            let draft = catalog
                .activation(
                    MODULE,
                    previous,
                    &old_release.definitions,
                    network(),
                    12,
                    [1; 32],
                )
                .unwrap();
            assert_eq!(draft.effective_height, 12);
            assert_eq!(draft.transitions, [SelectionTransitionV1::Activate(id)]);
            assert_eq!(draft.publish, [catalog.definitions[&id].clone()]);
            let applied = draft.apply(previous, &old_release.definitions).unwrap();
            let mut expected = previous.clone();
            expected.active.push(id);
            expected.active.sort_unstable();
            assert_eq!(applied.selection, expected);
            assert_eq!(catalog.unsupported(&expected), None);
            assert_eq!(old_release.unsupported(&expected), Some(id));
            assert_eq!(access(&expected, 12), Access::Enabled);
            assert!(preserves_reservation(catalog, previous, &expected));
            assert!(!preserves_reservation(catalog, &expected, previous));
            // Early publication alone has no effect. Re-selecting an active query is invalid.
            let published = catalog
                .activation(
                    MODULE,
                    previous,
                    &catalog.definitions,
                    network(),
                    12,
                    [1; 32],
                )
                .unwrap();
            assert!(published.publish.is_empty());
            assert_eq!(published.successor, draft.successor);
            assert!(
                catalog
                    .activation(
                        MODULE,
                        &expected,
                        &catalog.definitions,
                        network(),
                        13,
                        [2; 32]
                    )
                    .is_err()
            );
        }
    }

    /// Every services profile has its query, and the query names the same definition of a table
    /// as the native owners under these services.
    #[test]
    fn every_services_profile_has_a_query_over_the_tables_of_its_native_owners() {
        let catalog = release_catalog().unwrap();
        let queries = &catalog.vault_deposit_queries;
        for (id, descriptor) in &catalog.definitions {
            if matches!(descriptor, Descriptor::ServicesProfile(_)) {
                assert!(queries.contains_key(id), "no query under services {id:?}");
            }
        }
        let ironwood = &catalog.ironwood.as_ref().unwrap().world_storage;
        let (mut baseline, mut renewed) = (0, 0);
        for field in ["world.privacy_commitments", "world.smart_contract_state"] {
            let (original, successor) = (catalog.world_storage[field], ironwood[field]);
            for (id, descriptor) in &catalog.definitions {
                let Descriptor::Implementation(owner) = descriptor else {
                    continue;
                };
                if !catalog
                    .native_module(id)
                    .is_some_and(|module| NATIVE_BUNDLES.contains(&module))
                {
                    continue;
                }
                let query = &catalog.definitions[&queries[&owner.services_profile]];
                let Descriptor::Implementation(query) = query else {
                    unreachable!("a query is an implementation");
                };
                for (table, seen) in [(original, &mut baseline), (successor, &mut renewed)] {
                    if owner.reads.contains(&table) {
                        *seen += 1;
                        assert!(query.reads.contains(&table), "{field} under {id:?}");
                    }
                }
                assert_ne!(
                    query.reads.contains(&original),
                    query.reads.contains(&successor)
                );
            }
        }
        assert!(baseline > 0 && renewed > 0, "{baseline} {renewed}");
    }

    const NATIVE_BUNDLES: [&str; 3] = [
        crate::runtime::catalog::BASELINE_MODULE,
        crate::runtime::catalog::LIFECYCLE_MODULE,
        "iroha.ironwood.v1",
    ];

    /// Private payments replace two of the tables that the query reads. The query can still be
    /// added beside them, with and without the bridges and the trigger lifecycle.
    #[test]
    fn signed_vault_deposit_can_join_private_payments_and_bridges() {
        use crate::runtime::{catalog::additions::SCCP_RISK, ironwood};

        let catalog = release_catalog().unwrap();
        let base = &catalog.baseline;
        let private = ironwood::activation_change_set_for_selection(
            network(),
            12,
            [1; 32],
            base,
            &catalog.definitions,
        )
        .unwrap()
        .apply(base, &catalog.definitions)
        .unwrap()
        .selection;
        let add = |module: &str, current: &RootSelectionV1| {
            let next = catalog
                .activation(
                    module,
                    current,
                    &catalog.definitions,
                    network(),
                    12,
                    [1; 32],
                )
                .unwrap_or_else(|error| panic!("{module}: {error}"))
                .apply(current, &catalog.definitions)
                .unwrap()
                .selection;
            assert_eq!(catalog.unsupported(&next), None, "{module}");
            next
        };
        let bridges = [
            SCCP_RISK.module,
            "iroha.sccp.light_client.ton-testnet.v2",
            "iroha.sccp.light_client.solana-testnet.v1",
            "iroha.sccp.light_client.ethereum-sepolia.v1",
            "iroha.sccp.light_client.ethereum-mainnet.v2",
            "iroha.sccp.light_client.ton-testnet.v3",
            "iroha.sccp.light_client.ethereum-sepolia.v2",
            "iroha.sccp.light_client.solana-testnet.v2",
            "iroha.sccp.light_client.solana-testnet.v3",
            "iroha.sccp.light_client.solana-testnet.v4",
        ];
        let bridged = bridges
            .iter()
            .fold(private.clone(), |current, module| add(module, &current));
        let timed = catalog.clone().lifecycle_successor(&private).unwrap();
        for root in [&private, &bridged, &timed] {
            assert_eq!(access(root, 12), Access::Legacy);
            let selected = add(MODULE, root);
            assert_eq!(access(&selected, 12), Access::Enabled);
            assert!(ironwood::enabled(&selected));
            assert!(preserves_reservation(catalog, root, &selected));
        }
        // The bridges may also follow the query.
        let last = bridges
            .iter()
            .fold(add(MODULE, &private), |current, module| {
                add(module, &current)
            });
        assert_eq!(last, add(MODULE, &bridged));
        // A root that starts with the query gets no draft for either of them later.
        let first = add(MODULE, base);
        assert!(
            ironwood::activation_change_set_for_selection(
                network(),
                12,
                [1; 32],
                &first,
                &catalog.definitions,
            )
            .is_err()
        );
        assert!(catalog.clone().lifecycle_successor(&first).is_err());
    }

    #[test]
    fn a_services_change_keeps_the_signed_vault_deposit_and_signing_keys() {
        use crate::runtime::catalog::additions::{
            ACCOUNT_SIGNING_KEYS, IVM_C10, PARLIAMENT_ANONYMOUS,
        };
        let catalog = release_catalog().unwrap();
        let base = &catalog.baseline;
        let bootstrap = catalog
            .activation(
                PARLIAMENT_ANONYMOUS.module,
                base,
                &catalog.definitions,
                network(),
                10,
                [1; 32],
            )
            .unwrap();
        let parliament = &bootstrap
            .apply(base, &catalog.definitions)
            .unwrap()
            .selection;
        let advance = |module: &str, current: &RootSelectionV1| {
            catalog
                .activation(
                    module,
                    current,
                    &catalog.definitions,
                    network(),
                    12,
                    [1; 32],
                )
                .map(|change| {
                    change
                        .apply(current, &catalog.definitions)
                        .unwrap()
                        .selection
                })
        };
        // The installed signing-key addition retains independent baseline support.
        let direct = advance(ACCOUNT_SIGNING_KEYS.module, base).unwrap();
        assert_eq!(access(&direct, 12), Access::Legacy);
        let keys = advance(ACCOUNT_SIGNING_KEYS.module, parliament).unwrap();
        let wallet = &advance(MODULE, &keys).unwrap();
        assert_eq!(access(parliament, 12), Access::Legacy);
        assert_eq!(access(wallet, 12), Access::Enabled);
        assert_eq!(catalog.unsupported(wallet), None);
        assert!(preserves_reservation(catalog, &keys, wallet));
        let mut adopted = Vec::new();
        for addition in &catalog.additions {
            let Ok(narrow) = advance(addition.module, parliament) else {
                continue;
            };
            if narrow.services_profile == parliament.services_profile {
                continue;
            }
            let next = advance(addition.module, wallet).unwrap();
            assert_eq!(next.services_profile, narrow.services_profile);
            assert_eq!(catalog.unsupported(&next), None);
            assert_eq!(access(&next, 12), Access::Enabled);
            assert!(preserves_reservation(catalog, wallet, &next));
            let keys = next
                .bindings
                .iter()
                .find(|binding| binding.wire_id == ACCOUNT_SIGNING_KEYS.instructions[0])
                .unwrap();
            assert_eq!(
                catalog.native_module(&keys.implementation),
                Some(ACCOUNT_SIGNING_KEYS.module)
            );
            adopted.push(addition.module);
        }
        assert!(adopted.contains(&IVM_C10.module), "{adopted:?}");
    }

    #[test]
    fn signed_vault_deposit_closure_is_height_bound_and_never_restores_registry_reads() {
        let catalog = release_catalog().unwrap();
        let previous = &catalog.baseline;
        let id = catalog.vault_deposit_queries[&previous.services_profile];
        let draft = catalog
            .activation(
                MODULE,
                previous,
                &catalog.definitions,
                network(),
                12,
                [1; 32],
            )
            .unwrap();
        let selected = draft
            .apply(previous, &catalog.definitions)
            .unwrap()
            .selection;
        for restriction in [
            RestrictionV1::AdmissionClosed(15),
            RestrictionV1::CompletionOnly(15),
            RestrictionV1::Disabled(15),
            RestrictionV1::Deprecated(15),
        ] {
            let mut restricted = selected.clone();
            restricted.restrictions = vec![RestrictionEntryV1 {
                definition: id,
                restriction,
            }];
            restricted.check_closure(&catalog.definitions).unwrap();
            assert_eq!(access(&restricted, 14), Access::Enabled);
            let expected = if matches!(restriction, RestrictionV1::Deprecated(_)) {
                Access::Enabled
            } else {
                Access::Restricted
            };
            assert_eq!(access(&restricted, 15), expected);
            assert!(preserves_reservation(catalog, &selected, &restricted));
            assert!(!preserves_reservation(catalog, &restricted, previous));
        }
    }
}

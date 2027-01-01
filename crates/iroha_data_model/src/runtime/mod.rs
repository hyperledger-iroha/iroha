//! Live runtime upgrades (`specs/live_runtime_upgrades.md`).
//!
//! [`definition`](crate::runtime::definition) holds the immutable definitions and the root selections built from them;
//! [`lifecycle`](crate::runtime::lifecycle) holds change sets, validator support attestations, emergency containment,
//! adoption anchors and the stable rejections of the mechanism; [`obligation`](crate::runtime::obligation) holds the
//! obligations registered through the kernel, their completion capabilities and migration
//! cursors; [`checkpoint`](crate::runtime::checkpoint) holds the startup floor and the policy records a selection carries.
pub mod adoption;
pub mod axt_source_receipts;
pub mod carrier;
pub mod checkpoint;
pub mod child_admin;
pub mod deferred;
pub mod definition;
pub mod keyed_state;
pub mod lifecycle;
/// Kernel-owned captures of native AMX decisions and settlement.
pub mod native_amx;
/// Kernel-owned captures of native escrow custody.
pub mod native_escrow;
/// Destination-reserved native game transfers and original completion custody.
pub mod native_game;
pub mod obligation;
pub mod parliament_candidate_activation;
/// Certified retirement statements and bounded ordinary-write inclusion checks.
pub mod retirement;
/// Explicit one-time SoraFS successor authorization and certificate.
pub mod sorafs_repair;
pub mod taira_activation;
pub mod taira_keyed_state;
pub mod taira_parliament_bootstrap;
pub mod taira_read_scope;

/// Native implementation identity for complete compact trigger lifecycle capture.
pub const TRIGGER_LIFECYCLE_MODULE: &str = "iroha.trigger-lifecycle.v1";
/// Immutable service reference closure for compact evidence and reserved failure policy.
pub const TRIGGER_LIFECYCLE_SERVICE_CLOSURE: &[u8] =
    b"iroha:runtime:trigger-lifecycle:v1:cached-executables-block-work-and-native-progress";

/// The instruction wire IDs of the anonymous Parliament family
/// (`iroha.governance.parliament.anonymous.v1`). An activated family binds all four to its own
/// native implementation.
pub const PARLIAMENT_ANONYMOUS_WIRE_IDS: [&str; 4] = [
    crate::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1::WIRE_ID,
    crate::governance::anonymous_ballot::CreateAnonymousRuntimeUpgradeAttemptV1::WIRE_ID,
    crate::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1::WIRE_ID,
    crate::governance::anonymous_ballot::RegisterParliamentCredentialV1::WIRE_ID,
];

/// The four existing permission and role operations that move together when a root
/// selects owner-delegated restricted data space reads.
pub const RESTRICTED_READ_WIRE_IDS: [&str; 4] = [
    crate::isi::GrantBox::WIRE_ID,
    crate::isi::RevokeBox::WIRE_ID,
    crate::isi::register::RegisterBox::WIRE_ID,
    crate::isi::register::UnregisterBox::WIRE_ID,
];

/// Existing public ballot operations rebound together with citizen referendum creation.
pub const CITIZEN_REFERENDUM_BALLOT_WIRE_IDS: [&str; 2] = [
    "iroha.instruction.v1::governance::CastPlainBallot",
    "iroha.instruction.v1::governance::UpdatePlainConviction",
];

/// The three added Spartan instructions. Activation also rebinds the existing wallet ledger.
pub const KAGEMUSHA_SPARTAN_WIRE_IDS: [&str; 3] = [
    crate::isi::kagemusha_wallet::spartan::InstallKagemushaSpartanProgramsV1::WIRE_ID,
    crate::isi::kagemusha_wallet::spartan::ActivateKagemushaSpartanV1::WIRE_ID,
    crate::isi::kagemusha_wallet::spartan::UnloadKagemushaSpartanV1::WIRE_ID,
];

/// Smart contract and trigger registration under the C10 IVM profile.
pub const C10_WIRE_IDS: [&str; 2] = [
    crate::ivm_c10::RegisterSmartContractCodeC10V1::WIRE_ID,
    crate::ivm_c10::RegisterTriggerC10V1::WIRE_ID,
];

/// The kernel's obligation and authenticated startup boundary operations.
pub const RUNTIME_LIFECYCLE_WIRE_IDS: [&str; 4] = [
    crate::isi::runtime_obligation::RegisterRuntimeObligationV1::WIRE_ID,
    crate::isi::runtime_obligation::CompleteRuntimeObligationV1::WIRE_ID,
    crate::isi::runtime_boundary::RatifyRuntimeAdoptionAnchorV1::WIRE_ID,
    crate::isi::runtime_boundary::RaiseRuntimeStartupFloorV1::WIRE_ID,
];

/// Executing-contract bridge to the kernel obligation registry.
pub const CONTRACT_LIFECYCLE_WIRE_IDS: [&str; 1] =
    [crate::isi::runtime_obligation::RegisterContractRuntimeObligationV1::WIRE_ID];

/// Stock checkpoint and settlement interfaces installed together at the session storage cutover.
pub const STOCK_REPLAY_WIRE_IDS: [&str; 2] = [
    crate::isi::game::CommitStockCheckpointV1::WIRE_ID,
    crate::isi::game::SettleStockSessionV1::WIRE_ID,
];

/// Owners of the complete binding groups supported by the compact lifecycle witness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LifecycleBindingOwners {
    /// Native bundle that produces compact trigger lifecycle records.
    pub lifecycle: definition::DefinitionId,
    /// Owner of all four anonymous Parliament interfaces after bootstrap.
    pub parliament: Option<definition::DefinitionId>,
    /// Separate owner of account signing-key changes on the Parliament lifecycle profile.
    pub signing_key: Option<definition::DefinitionId>,
    /// Separate owner of all four permission and role wires after read delegation.
    pub restricted_read: Option<definition::DefinitionId>,
    /// Separate owner of citizen referendum creation and both public ballot operations.
    pub citizen_referenda: Option<definition::DefinitionId>,
    /// Separate owner of the metadata instruction on the application poll composition.
    pub application_polls: Option<definition::DefinitionId>,
    /// Owner of the three Spartan interfaces and rebound wallet ledger after enactment.
    pub spartan: Option<definition::DefinitionId>,
    /// Owner of both C10 registration interfaces.
    pub c10: Option<definition::DefinitionId>,
    /// Owner of the four kernel lifecycle interfaces.
    pub kernel: Option<definition::DefinitionId>,
    /// Owner of the executing-contract bridge, which requires the kernel lifecycle.
    pub contract: Option<definition::DefinitionId>,
    /// Owner of the Stock replay interfaces, which require the kernel lifecycle.
    pub stock: Option<definition::DefinitionId>,
}

/// Classify every binding in constant space. Callers authenticate these owners against
/// the release catalog or its generated SDK identities.
#[must_use]
pub fn lifecycle_binding_owners(
    selection: &definition::RootSelectionV1,
) -> Option<LifecycleBindingOwners> {
    use crate::isi::account_signing_key::SetAccountSigningKeyV1;
    use crate::isi::kagemusha_wallet::KagemushaWalletLedgerV1;
    let mut lifecycle = None;
    let mut ledger = None;
    let mut signing_key = None;
    let mut permissions = [None; RESTRICTED_READ_WIRE_IDS.len()];
    let mut ballots = [None; CITIZEN_REFERENDUM_BALLOT_WIRE_IDS.len()];
    let mut citizen_referenda = None;
    let mut metadata = None;
    let mut parliament = [None; PARLIAMENT_ANONYMOUS_WIRE_IDS.len()];
    let mut spartan = [None; KAGEMUSHA_SPARTAN_WIRE_IDS.len()];
    let mut c10 = [None; C10_WIRE_IDS.len()];
    let mut kernel = [None; RUNTIME_LIFECYCLE_WIRE_IDS.len()];
    let mut contract = [None; CONTRACT_LIFECYCLE_WIRE_IDS.len()];
    let mut stock = [None; STOCK_REPLAY_WIRE_IDS.len()];
    for binding in &selection.bindings {
        let slot = if binding.wire_id == KagemushaWalletLedgerV1::WIRE_ID {
            &mut ledger
        } else if binding.wire_id == SetAccountSigningKeyV1::WIRE_ID {
            &mut signing_key
        } else if binding.wire_id == crate::isi::SetKeyValueBox::WIRE_ID {
            &mut metadata
        } else if binding.wire_id
            == crate::isi::citizen_referendum::CreateCitizenReferendumV1::WIRE_ID
        {
            &mut citizen_referenda
        } else if let Some(i) = RESTRICTED_READ_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut permissions[i]
        } else if let Some(i) = CITIZEN_REFERENDUM_BALLOT_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut ballots[i]
        } else if let Some(i) = PARLIAMENT_ANONYMOUS_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut parliament[i]
        } else if let Some(i) = KAGEMUSHA_SPARTAN_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut spartan[i]
        } else if let Some(i) = C10_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut c10[i]
        } else if let Some(i) = RUNTIME_LIFECYCLE_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut kernel[i]
        } else if let Some(i) = CONTRACT_LIFECYCLE_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut contract[i]
        } else if let Some(i) = STOCK_REPLAY_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            &mut stock[i]
        } else {
            if *lifecycle.get_or_insert(binding.implementation) != binding.implementation {
                return None;
            }
            continue;
        };
        if slot.replace(binding.implementation).is_some() {
            return None;
        }
    }
    let lifecycle = lifecycle.or(ledger).or(metadata)?;
    // Each fixed group is entirely absent or entirely present under one owner.
    for group in [
        &parliament[..],
        &permissions,
        &ballots,
        &spartan,
        &c10,
        &kernel,
        &contract,
        &stock,
    ] {
        if !group.iter().all(|id| *id == group[0]) {
            return None;
        }
    }
    // Before rebinding these are ordinary lifecycle wires. Only the
    // Parliament signing-key profile has separately qualified compact witnesses.
    let restricted_read = permissions[0].filter(|owner| *owner != lifecycle);
    let application_polls = metadata.filter(|owner| *owner != lifecycle);
    if ballots[0].filter(|owner| *owner != lifecycle) != citizen_referenda
        || (restricted_read.is_some() || citizen_referenda.is_some() || application_polls.is_some())
            && signing_key.is_none()
    {
        return None;
    }
    let parliament = parliament[0];
    let spartan = spartan[0];
    let c10 = c10[0];
    let kernel = kernel[0];
    let contract = contract[0];
    let stock = stock[0];
    if signing_key.is_some() && parliament.is_none()
        || spartan.is_some() && (parliament.is_none() || ledger != spartan)
        || ledger.is_some_and(|owner| owner != spartan.unwrap_or(lifecycle))
        || (contract.is_some() || stock.is_some()) && kernel.is_none()
    {
        return None;
    }
    let owners = [
        Some(lifecycle),
        parliament,
        signing_key,
        restricted_read,
        citizen_referenda,
        application_polls,
        spartan,
        c10,
        kernel,
        contract,
        stock,
    ];
    for (index, owner) in owners.iter().enumerate() {
        if let Some(id) = owner
            && (owners[..index].contains(owner) || selection.active.binary_search(id).is_err())
        {
            return None;
        }
    }
    Some(LifecycleBindingOwners {
        lifecycle,
        parliament,
        signing_key,
        restricted_read,
        citizen_referenda,
        application_polls,
        spartan,
        c10,
        kernel,
        contract,
        stock,
    })
}

#[cfg(test)]
mod lifecycle_owner_tests {
    use super::{
        C10_WIRE_IDS, CITIZEN_REFERENDUM_BALLOT_WIRE_IDS, CONTRACT_LIFECYCLE_WIRE_IDS,
        KAGEMUSHA_SPARTAN_WIRE_IDS, LifecycleBindingOwners, PARLIAMENT_ANONYMOUS_WIRE_IDS,
        RESTRICTED_READ_WIRE_IDS, RUNTIME_LIFECYCLE_WIRE_IDS, STOCK_REPLAY_WIRE_IDS,
        definition::{BindingV1, DefinitionId, RootSelectionV1},
        lifecycle_binding_owners,
    };

    fn binding(wire_id: &str, owner: u8) -> BindingV1 {
        BindingV1 {
            wire_id: wire_id.into(),
            interface: DefinitionId([0x10; 32]),
            implementation: DefinitionId([owner; 32]),
        }
    }

    fn selection(bindings: Vec<BindingV1>) -> RootSelectionV1 {
        RootSelectionV1 {
            kernel: DefinitionId([1; 32]),
            commitment_profile: DefinitionId([2; 32]),
            services_profile: DefinitionId([3; 32]),
            installed_storage: Vec::new(),
            active: bindings
                .iter()
                .map(|binding| binding.implementation)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            bindings,
            restrictions: Vec::new(),
            completion_closures: Vec::new(),
        }
    }

    #[test]
    fn parliament_requires_its_four_bindings_and_an_active_lifecycle_owner() {
        let bundle = vec![binding("iroha.log", 7), binding("iroha.custom", 7)];
        assert_eq!(
            lifecycle_binding_owners(&selection(bundle.clone())),
            Some(LifecycleBindingOwners {
                lifecycle: DefinitionId([7; 32]),
                parliament: None,
                signing_key: None,
                restricted_read: None,
                citizen_referenda: None,
                application_polls: None,
                spartan: None,
                c10: None,
                kernel: None,
                contract: None,
                stock: None,
            })
        );
        // The activated family: all four wires, one other owner.
        let mut activated = bundle.clone();
        activated.extend(
            PARLIAMENT_ANONYMOUS_WIRE_IDS
                .iter()
                .map(|wire| binding(wire, 9)),
        );
        assert_eq!(
            lifecycle_binding_owners(&selection(activated.clone())),
            Some(LifecycleBindingOwners {
                lifecycle: DefinitionId([7; 32]),
                parliament: Some(DefinitionId([9; 32])),
                signing_key: None,
                restricted_read: None,
                citizen_referenda: None,
                application_polls: None,
                spartan: None,
                c10: None,
                kernel: None,
                contract: None,
                stock: None,
            })
        );
        let mut inactive = selection(activated.clone());
        inactive.active.retain(|id| id != &DefinitionId([9; 32]));
        assert_eq!(lifecycle_binding_owners(&inactive), None);
        // An unrelated second owner is refused, with or without the family.
        let mut unrelated = activated.clone();
        unrelated.push(binding("iroha.other", 9));
        assert_eq!(lifecycle_binding_owners(&selection(unrelated)), None);
        let mut unrelated = bundle.clone();
        unrelated.push(binding("iroha.other", 8));
        assert_eq!(lifecycle_binding_owners(&selection(unrelated)), None);
        // A family bound in part, or split across owners, is refused.
        let mut partial = bundle.clone();
        partial.extend(
            PARLIAMENT_ANONYMOUS_WIRE_IDS[..3]
                .iter()
                .map(|wire| binding(wire, 9)),
        );
        assert_eq!(lifecycle_binding_owners(&selection(partial)), None);
        let mut duplicate = activated.clone();
        duplicate.last_mut().unwrap().wire_id = PARLIAMENT_ANONYMOUS_WIRE_IDS[0].into();
        assert_eq!(lifecycle_binding_owners(&selection(duplicate)), None);
        let mut split = activated;
        split.last_mut().unwrap().implementation = DefinitionId([8; 32]);
        assert_eq!(lifecycle_binding_owners(&selection(split)), None);
        // The family alone has no lifecycle bundle; nothing at all has no owner.
        let family_only = PARLIAMENT_ANONYMOUS_WIRE_IDS
            .iter()
            .map(|wire| binding(wire, 9))
            .collect();
        assert_eq!(lifecycle_binding_owners(&selection(family_only)), None);
        assert_eq!(lifecycle_binding_owners(&selection(Vec::new())), None);
    }

    #[test]
    fn signing_key_requires_parliament_and_one_distinct_active_owner() {
        let wire = crate::isi::account_signing_key::SetAccountSigningKeyV1::WIRE_ID;
        let mut root = vec![binding("iroha.log", 7), binding(wire, 17)];
        assert_eq!(lifecycle_binding_owners(&selection(root.clone())), None);
        root.extend(PARLIAMENT_ANONYMOUS_WIRE_IDS.map(|id| binding(id, 9)));
        let selected = selection(root.clone());
        let encoded = norito::encode_canonical(&selected).unwrap();
        let decoded = norito::decode_canonical::<RootSelectionV1>(&encoded).unwrap();
        assert_eq!(decoded, selected);
        let owners = lifecycle_binding_owners(&decoded).unwrap();
        assert_eq!(owners.lifecycle, DefinitionId([7; 32]));
        assert_eq!(owners.parliament, Some(DefinitionId([9; 32])));
        assert_eq!(owners.signing_key, Some(DefinitionId([17; 32])));

        let mut inactive = selected;
        inactive.active.retain(|id| *id != DefinitionId([17; 32]));
        assert_eq!(lifecycle_binding_owners(&inactive), None);
        for owner in [7, 9] {
            let mut shared = root.clone();
            shared[1] = binding(wire, owner);
            assert_eq!(lifecycle_binding_owners(&selection(shared)), None);
        }
        let mut duplicate = root.clone();
        duplicate.push(binding(wire, 17));
        assert_eq!(lifecycle_binding_owners(&selection(duplicate)), None);
        root[1].wire_id.push_str(".unknown");
        assert_eq!(lifecycle_binding_owners(&selection(root)), None);
    }

    #[test]
    fn application_poll_witness_requires_a_distinct_active_metadata_owner_and_signing_keys() {
        let wire = crate::isi::SetKeyValueBox::WIRE_ID;
        let keys = crate::isi::account_signing_key::SetAccountSigningKeyV1::WIRE_ID;
        let mut root = vec![binding("iroha.log", 7), binding(wire, 7)];
        root.extend(PARLIAMENT_ANONYMOUS_WIRE_IDS.map(|id| binding(id, 9)));
        assert!(
            lifecycle_binding_owners(&selection(root.clone()))
                .unwrap()
                .application_polls
                .is_none()
        );
        root[1] = binding(wire, 20);
        assert_eq!(lifecycle_binding_owners(&selection(root.clone())), None);
        root.push(binding(keys, 17));
        let mut selected = selection(root.clone());
        let owners = lifecycle_binding_owners(&selected).unwrap();
        assert_eq!(owners.lifecycle, DefinitionId([7; 32]));
        assert_eq!(owners.application_polls, Some(DefinitionId([20; 32])));
        selected.active.retain(|id| *id != DefinitionId([20; 32]));
        assert_eq!(lifecycle_binding_owners(&selected), None);
        let mut duplicate = root.clone();
        duplicate.push(binding(wire, 20));
        assert_eq!(lifecycle_binding_owners(&selection(duplicate)), None);
        for owner in [9, 17] {
            root[1] = binding(wire, owner);
            assert_eq!(lifecycle_binding_owners(&selection(root.clone())), None);
        }
    }

    #[test]
    fn signing_key_witness_classifies_only_complete_permission_and_referendum_rebinds() {
        use crate::isi::{
            account_signing_key::SetAccountSigningKeyV1,
            citizen_referendum::CreateCitizenReferendumV1,
        };
        let keys = SetAccountSigningKeyV1::WIRE_ID;
        let create = CreateCitizenReferendumV1::WIRE_ID;
        for delegation in [false, true] {
            for referenda in [false, true] {
                let mut root = vec![binding("iroha.log", 7), binding(keys, 17)];
                root.extend(PARLIAMENT_ANONYMOUS_WIRE_IDS.map(|wire| binding(wire, 9)));
                root.extend(
                    RESTRICTED_READ_WIRE_IDS
                        .map(|wire| binding(wire, if delegation { 18 } else { 7 })),
                );
                root.extend(
                    CITIZEN_REFERENDUM_BALLOT_WIRE_IDS
                        .map(|wire| binding(wire, if referenda { 19 } else { 7 })),
                );
                if referenda {
                    root.push(binding(create, 19));
                }
                let selected = selection(root.clone());
                let encoded = norito::encode_canonical(&selected).unwrap();
                let decoded = norito::decode_canonical::<RootSelectionV1>(&encoded).unwrap();
                assert_eq!(selected, decoded);
                let owners = lifecycle_binding_owners(&decoded).unwrap();
                assert_eq!(
                    owners.restricted_read,
                    delegation.then_some(DefinitionId([18; 32]))
                );
                assert_eq!(
                    owners.citizen_referenda,
                    referenda.then_some(DefinitionId([19; 32]))
                );
                for wire in RESTRICTED_READ_WIRE_IDS
                    .into_iter()
                    .chain(CITIZEN_REFERENDUM_BALLOT_WIRE_IDS)
                {
                    let mut changed = root.clone();
                    let index = changed.iter().position(|b| b.wire_id == wire).unwrap();
                    let original = changed.remove(index);
                    assert_eq!(lifecycle_binding_owners(&selection(changed.clone())), None);
                    changed.push(binding(wire, 20));
                    assert_eq!(lifecycle_binding_owners(&selection(changed.clone())), None);
                    changed.push(original);
                    assert_eq!(lifecycle_binding_owners(&selection(changed)), None);
                }
                if referenda {
                    let mut partial = root.clone();
                    partial.retain(|b| b.wire_id != create);
                    assert_eq!(lifecycle_binding_owners(&selection(partial)), None);
                }
                if delegation || referenda {
                    let mut missing = root.clone();
                    missing.retain(|b| b.wire_id != keys);
                    assert_eq!(lifecycle_binding_owners(&selection(missing)), None);
                    let mut inactive = decoded;
                    let id = owners.restricted_read.or(owners.citizen_referenda).unwrap();
                    inactive.active.retain(|owner| *owner != id);
                    assert_eq!(lifecycle_binding_owners(&inactive), None);
                }
                if delegation && referenda {
                    for row in &mut root {
                        if row.implementation == DefinitionId([19; 32]) {
                            row.implementation = DefinitionId([18; 32]);
                        }
                    }
                    assert_eq!(lifecycle_binding_owners(&selection(root)), None);
                }
            }
        }
    }

    #[test]
    fn spartan_requires_the_rebound_ledger_and_every_added_wire() {
        use crate::isi::kagemusha_wallet::KagemushaWalletLedgerV1;
        let ledger = KagemushaWalletLedgerV1::WIRE_ID;
        let mut root = vec![binding("iroha.log", 7), binding(ledger, 7)];
        root.extend(PARLIAMENT_ANONYMOUS_WIRE_IDS.map(|wire| binding(wire, 9)));
        assert_eq!(
            lifecycle_binding_owners(&selection(root.clone()))
                .unwrap()
                .spartan,
            None
        );
        root.extend(KAGEMUSHA_SPARTAN_WIRE_IDS.map(|wire| binding(wire, 11)));
        assert_eq!(lifecycle_binding_owners(&selection(root.clone())), None);
        root[1] = binding(ledger, 11);
        let valid = selection(root.clone());
        assert_eq!(
            lifecycle_binding_owners(&valid),
            Some(LifecycleBindingOwners {
                lifecycle: DefinitionId([7; 32]),
                parliament: Some(DefinitionId([9; 32])),
                signing_key: None,
                restricted_read: None,
                citizen_referenda: None,
                application_polls: None,
                spartan: Some(DefinitionId([11; 32])),
                c10: None,
                kernel: None,
                contract: None,
                stock: None,
            })
        );
        for wire in KAGEMUSHA_SPARTAN_WIRE_IDS.into_iter().chain([ledger]) {
            let mut partial = root.clone();
            partial.retain(|b| b.wire_id != wire);
            assert_eq!(lifecycle_binding_owners(&selection(partial)), None);
            let mut duplicate = root.clone();
            duplicate.push(binding(wire, 11));
            assert_eq!(lifecycle_binding_owners(&selection(duplicate)), None);
        }
        let mut split = root.clone();
        split.last_mut().unwrap().implementation = DefinitionId([12; 32]);
        assert_eq!(lifecycle_binding_owners(&selection(split)), None);
        let mut foreign = root;
        foreign.push(binding("iroha.other", 11));
        assert_eq!(lifecycle_binding_owners(&selection(foreign)), None);
        let mut inactive = valid;
        inactive.active.retain(|id| *id != DefinitionId([11; 32]));
        assert_eq!(lifecycle_binding_owners(&inactive), None);
    }

    #[test]
    fn c10_is_independent_and_the_contract_bridge_requires_the_kernel() {
        for c10 in [false, true] {
            for kernel in [false, true] {
                for contract in [false, true] {
                    let mut root = vec![binding("iroha.log", 7)];
                    if c10 {
                        root.extend(C10_WIRE_IDS.map(|wire| binding(wire, 12)));
                    }
                    if kernel {
                        root.extend(RUNTIME_LIFECYCLE_WIRE_IDS.map(|wire| binding(wire, 13)));
                    }
                    if contract {
                        root.extend(CONTRACT_LIFECYCLE_WIRE_IDS.map(|wire| binding(wire, 14)));
                    }
                    let expected = (!contract || kernel).then_some(LifecycleBindingOwners {
                        lifecycle: DefinitionId([7; 32]),
                        parliament: None,
                        signing_key: None,
                        restricted_read: None,
                        citizen_referenda: None,
                        application_polls: None,
                        spartan: None,
                        c10: c10.then_some(DefinitionId([12; 32])),
                        kernel: kernel.then_some(DefinitionId([13; 32])),
                        contract: contract.then_some(DefinitionId([14; 32])),
                        stock: None,
                    });
                    assert_eq!(lifecycle_binding_owners(&selection(root)), expected);
                }
            }
        }
    }

    #[test]
    fn stock_requires_the_kernel_and_its_own_active_owner() {
        let mut root = vec![binding(
            "iroha.instruction.v1::game::CommitGameCheckpointV1",
            7,
        )];
        root.extend(STOCK_REPLAY_WIRE_IDS.map(|wire| binding(wire, 16)));
        assert_eq!(lifecycle_binding_owners(&selection(root.clone())), None);
        root.extend(RUNTIME_LIFECYCLE_WIRE_IDS.map(|wire| binding(wire, 13)));
        let owners = lifecycle_binding_owners(&selection(root.clone())).unwrap();
        assert_eq!(owners.lifecycle, DefinitionId([7; 32]));
        assert_eq!(owners.kernel, Some(DefinitionId([13; 32])));
        assert_eq!(owners.stock, Some(DefinitionId([16; 32])));
        let mut wrong_wire = root;
        wrong_wire[1].wire_id.push_str(".unknown");
        assert_eq!(lifecycle_binding_owners(&selection(wrong_wire)), None);
    }

    #[test]
    fn composed_lifecycle_groups_require_exact_wires_and_distinct_active_owners() {
        use crate::isi::kagemusha_wallet::KagemushaWalletLedgerV1;
        let mut root = vec![
            binding("iroha.log", 7),
            binding(KagemushaWalletLedgerV1::WIRE_ID, 11),
        ];
        root.extend(PARLIAMENT_ANONYMOUS_WIRE_IDS.map(|wire| binding(wire, 9)));
        root.extend(KAGEMUSHA_SPARTAN_WIRE_IDS.map(|wire| binding(wire, 11)));
        let groups = [
            (&C10_WIRE_IDS[..], 12),
            (&RUNTIME_LIFECYCLE_WIRE_IDS[..], 13),
            (&CONTRACT_LIFECYCLE_WIRE_IDS[..], 14),
            (&STOCK_REPLAY_WIRE_IDS[..], 16),
        ];
        for (wires, owner) in groups {
            root.extend(wires.iter().map(|wire| binding(wire, owner)));
        }
        assert_eq!(
            lifecycle_binding_owners(&selection(root.clone())),
            Some(LifecycleBindingOwners {
                lifecycle: DefinitionId([7; 32]),
                parliament: Some(DefinitionId([9; 32])),
                signing_key: None,
                restricted_read: None,
                citizen_referenda: None,
                application_polls: None,
                spartan: Some(DefinitionId([11; 32])),
                c10: Some(DefinitionId([12; 32])),
                kernel: Some(DefinitionId([13; 32])),
                contract: Some(DefinitionId([14; 32])),
                stock: Some(DefinitionId([16; 32])),
            })
        );
        for (wires, owner) in groups {
            for &wire in wires {
                let mut duplicate = root.clone();
                duplicate.push(binding(wire, owner));
                assert_eq!(lifecycle_binding_owners(&selection(duplicate)), None);
                if wires.len() > 1 {
                    let mut partial = root.clone();
                    partial.retain(|b| b.wire_id != wire);
                    assert_eq!(lifecycle_binding_owners(&selection(partial.clone())), None);
                    partial.push(binding(wire, 15));
                    assert_eq!(lifecycle_binding_owners(&selection(partial)), None);
                }
            }
            let mut inactive = selection(root.clone());
            inactive
                .active
                .retain(|id| *id != DefinitionId([owner; 32]));
            assert_eq!(lifecycle_binding_owners(&inactive), None);
            for other in [7, 9, 11, 12, 13, 14, 16] {
                if other == owner {
                    continue;
                }
                let mut shared = root.clone();
                for binding in &mut shared {
                    if binding.implementation == DefinitionId([owner; 32]) {
                        binding.implementation = DefinitionId([other; 32]);
                    }
                }
                assert_eq!(lifecycle_binding_owners(&selection(shared)), None);
            }
        }
    }
}

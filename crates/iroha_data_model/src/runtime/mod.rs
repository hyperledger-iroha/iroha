//! Live runtime upgrades (`specs/live_runtime_upgrades.md`).
//!
//! [`definition`](crate::runtime::definition) holds the immutable definitions and the root selections built from them;
//! [`lifecycle`](crate::runtime::lifecycle) holds change sets, validator support attestations, emergency containment,
//! adoption anchors and the stable rejections of the mechanism; [`obligation`](crate::runtime::obligation) holds the
//! obligations registered through the kernel, their completion capabilities and migration
//! cursors; [`checkpoint`](crate::runtime::checkpoint) holds the startup floor and the policy records a selection carries.
pub mod adoption;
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

/// The three added Spartan instructions. Activation also rebinds the existing wallet ledger.
pub const KAGEMUSHA_SPARTAN_WIRE_IDS: [&str; 3] = [
    crate::isi::kagemusha_wallet::spartan::InstallKagemushaSpartanProgramsV1::WIRE_ID,
    crate::isi::kagemusha_wallet::spartan::ActivateKagemushaSpartanV1::WIRE_ID,
    crate::isi::kagemusha_wallet::spartan::UnloadKagemushaSpartanV1::WIRE_ID,
];

/// Owners of the complete binding groups supported by the compact lifecycle witness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LifecycleBindingOwners {
    /// Native bundle that produces compact trigger lifecycle records.
    pub lifecycle: definition::DefinitionId,
    /// Owner of all four anonymous Parliament interfaces after bootstrap.
    pub parliament: Option<definition::DefinitionId>,
    /// Owner of the three Spartan interfaces and rebound wallet ledger after enactment.
    pub spartan: Option<definition::DefinitionId>,
}

/// Classify every binding in constant space. Callers authenticate these owners against
/// the release catalog or its generated SDK identities.
#[must_use]
pub fn lifecycle_binding_owners(
    selection: &definition::RootSelectionV1,
) -> Option<LifecycleBindingOwners> {
    use crate::isi::kagemusha_wallet::KagemushaWalletLedgerV1;
    let mut lifecycle = None;
    let mut ledger = None;
    let mut parliament = [None; PARLIAMENT_ANONYMOUS_WIRE_IDS.len()];
    let mut spartan = [None; KAGEMUSHA_SPARTAN_WIRE_IDS.len()];
    for binding in &selection.bindings {
        let slot = if binding.wire_id == KagemushaWalletLedgerV1::WIRE_ID {
            &mut ledger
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
    let lifecycle = lifecycle.or(ledger)?;
    // Each fixed group is entirely absent or entirely present under one owner.
    if !parliament.iter().all(|id| *id == parliament[0])
        || !spartan.iter().all(|id| *id == spartan[0])
    {
        return None;
    }
    let parliament = parliament[0];
    let spartan = spartan[0];
    if spartan.is_some() && (parliament.is_none() || spartan == parliament || ledger != spartan)
        || ledger.is_some_and(|owner| owner != spartan.unwrap_or(lifecycle))
        || [parliament, spartan].contains(&Some(lifecycle))
        || [Some(lifecycle), parliament, spartan]
            .into_iter()
            .flatten()
            .any(|id| selection.active.binary_search(&id).is_err())
    {
        return None;
    }
    Some(LifecycleBindingOwners {
        lifecycle,
        parliament,
        spartan,
    })
}

#[cfg(test)]
mod lifecycle_owner_tests {
    use super::{
        KAGEMUSHA_SPARTAN_WIRE_IDS, LifecycleBindingOwners, PARLIAMENT_ANONYMOUS_WIRE_IDS,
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
                spartan: None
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
                spartan: None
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
                spartan: Some(DefinitionId([11; 32]))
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
}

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
/// native implementation, beside the native bundle that owns every other binding.
pub const PARLIAMENT_ANONYMOUS_WIRE_IDS: [&str; 4] = [
    crate::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1::WIRE_ID,
    crate::governance::anonymous_ballot::CreateAnonymousRuntimeUpgradeAttemptV1::WIRE_ID,
    crate::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1::WIRE_ID,
    crate::governance::anonymous_ballot::RegisterParliamentCredentialV1::WIRE_ID,
];

/// Identify the lifecycle bundle and the optional owner of exactly the four anonymous
/// Parliament bindings. The caller authenticates these identities against its release.
/// The binding scan uses constant space on the witness producer's paid read path.
#[must_use]
pub fn lifecycle_binding_owners(
    selection: &definition::RootSelectionV1,
) -> Option<(definition::DefinitionId, Option<definition::DefinitionId>)> {
    let mut lifecycle = None;
    let mut parliament = None;
    let mut seen = [false; PARLIAMENT_ANONYMOUS_WIRE_IDS.len()];
    for binding in &selection.bindings {
        let owner = if let Some(index) = PARLIAMENT_ANONYMOUS_WIRE_IDS
            .iter()
            .position(|wire| *wire == binding.wire_id)
        {
            if core::mem::replace(&mut seen[index], true) {
                return None;
            }
            &mut parliament
        } else {
            &mut lifecycle
        };
        if *owner.get_or_insert(binding.implementation) != binding.implementation {
            return None;
        }
    }
    let lifecycle = lifecycle?;
    if selection.active.binary_search(&lifecycle).is_err()
        || parliament.is_some_and(|owner| {
            owner == lifecycle
                || selection.active.binary_search(&owner).is_err()
                || !seen.into_iter().all(|present| present)
        })
    {
        return None;
    }
    Some((lifecycle, parliament))
}

#[cfg(test)]
mod lifecycle_owner_tests {
    use super::{
        PARLIAMENT_ANONYMOUS_WIRE_IDS,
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
    fn the_family_is_the_only_second_owner_a_lifecycle_root_may_have() {
        let bundle = vec![binding("iroha.log", 7), binding("iroha.custom", 7)];
        assert_eq!(
            lifecycle_binding_owners(&selection(bundle.clone())),
            Some((DefinitionId([7; 32]), None))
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
            Some((DefinitionId([7; 32]), Some(DefinitionId([9; 32]))))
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
}

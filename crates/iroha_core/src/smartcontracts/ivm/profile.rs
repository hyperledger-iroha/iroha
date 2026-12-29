//! Resolution of the IVM execution profile of an artifact, contract or invocation.
//!
//! All host profiles share one instruction set, fixed header and independently bound metering schedules. A manifest,
//! artifact, or prepared object identifies the host policy. The execution root selects
//! named policies, and the ordinary ABI V1 interface is available from genesis.
//! Governed registration and result services do not change an artifact's profile.
//! Selection alone does not authorize invocation. The host rechecks applicable restrictions
//! at execution height, including for a cache hit.

use std::sync::OnceLock;

use iroha_data_model::runtime::definition::{
    DefinitionDescriptorV1, DefinitionId, HostProfileDescriptorV1,
};
use ivm::{IvmProfileId, SyscallPolicy};
use mv::storage::StorageReadOnly as _;

use crate::state::WorldReadOnly;

/// ABI version every implemented profile declares.
const ABI_VERSION: u16 = 1;

/// One execution profile resolved for a root.
///
/// `definition_id` and `metering_id` are those of the host-profile definition this release
/// publishes for the profile. A root activates the profile by selecting a host-profile
/// definition with the same ABI version, ABI hash and metering schedule ([`activates`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedIvmProfile {
    id: IvmProfileId,
    definition_id: DefinitionId,
    metering_id: [u8; 32],
}

impl ResolvedIvmProfile {
    /// The compiled profile of a named host policy.
    ///
    /// This names an implemented profile; it does not establish that any root selects it.
    pub(crate) fn of_policy(policy: SyscallPolicy) -> Self {
        Self::of_id(IvmProfileId::of_policy(policy))
    }

    /// The compiled profile of a cache or VM identity.
    pub(crate) fn of_id(id: IvmProfileId) -> Self {
        static C10_ABI_V1: OnceLock<ResolvedIvmProfile> = OnceLock::new();
        static C10_RUNTIME_LIFECYCLE: OnceLock<ResolvedIvmProfile> = OnceLock::new();
        static C10_GENERIC_CARRIER: OnceLock<ResolvedIvmProfile> = OnceLock::new();
        static C10_ORACLE: OnceLock<ResolvedIvmProfile> = OnceLock::new();
        static C10_AXT_PAIR: OnceLock<ResolvedIvmProfile> = OnceLock::new();
        let compiled = match id.policy() {
            SyscallPolicy::AbiV1 => &C10_ABI_V1,
            SyscallPolicy::AbiV1RuntimeLifecycle => &C10_RUNTIME_LIFECYCLE,
            SyscallPolicy::AbiV1GenericCarrier => &C10_GENERIC_CARRIER,
            SyscallPolicy::AbiV1Oracle => &C10_ORACLE,
            SyscallPolicy::AbiV1AxtPair => &C10_AXT_PAIR,
        };
        *compiled.get_or_init(|| Self::compile(id))
    }

    /// The ordinary ABI V1 profile for registration, raw execution, triggers and upgrades.
    pub(crate) fn interface_default() -> Self {
        Self::of_policy(SyscallPolicy::AbiV1)
    }

    fn compile(id: IvmProfileId) -> Self {
        let Some(schedule) = ivm::gas::schedule_hash_for_policy(id.policy()) else {
            return Self {
                id,
                definition_id: DefinitionId([0; 32]),
                metering_id: [0; 32],
            };
        };
        let metering_id: [u8; 32] = schedule.into();
        let descriptor = DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
            abi_version: ABI_VERSION,
            abi_hash: id.abi_hash(),
            metering: metering_id,
        });
        // A host-profile descriptor is three fixed-width fields: it always validates and
        // encodes. The all-zero identity names no definition, so a failure selects nothing.
        let definition_id = descriptor.id().unwrap_or(DefinitionId([0; 32]));
        Self {
            id,
            definition_id,
            metering_id,
        }
    }

    /// Compiled identity bound into cache keys.
    pub(crate) const fn id(&self) -> IvmProfileId {
        self.id
    }

    /// ABI descriptor of the profile, as artifacts and manifests carry it.
    pub(crate) fn abi(&self) -> [u8; 32] {
        self.id.abi_hash()
    }

    /// Host-profile definition this release publishes for the profile.
    pub(crate) const fn definition_id(&self) -> DefinitionId {
        self.definition_id
    }

    /// Metering schedule the published definition binds.
    pub(crate) const fn metering_id(&self) -> [u8; 32] {
        self.metering_id
    }

    /// Whether every root may use the profile without selecting a definition for it.
    pub(crate) fn is_implicit(&self) -> bool {
        self.id == IvmProfileId::C10_ABI_V1
    }
}

/// The profile a path with no root in scope applies to artifact bytes: the interface profile
/// (stateless transaction acceptance, stateless overlays, access-set fences derived before a root
/// is chosen). A path with a root resolves with [`resolve_artifact`].
pub(crate) fn interface_profile_id() -> IvmProfileId {
    ResolvedIvmProfile::interface_default().id()
}

/// Whether the published definition `id` is a host profile that activates `profile`.
pub(crate) fn activates(
    world: &impl WorldReadOnly,
    id: &DefinitionId,
    profile: ResolvedIvmProfile,
) -> bool {
    if *id == DefinitionId([0; 32]) || *id != profile.definition_id() {
        return false;
    }
    // Recheck the receipt owner even for a cached artifact. The host alone
    // grants no authority to use a shared proof on a root without receipts.
    if profile.id() == IvmProfileId::C10_AXT_PAIR
        && iroha_data_model::runtime::axt_source_receipts::selected(
            world.runtime_selection(),
            &crate::runtime::change_set::PublishedDefinitions(world.runtime_definitions()),
        ) != Ok(true)
    {
        return false;
    }
    matches!(
        world.runtime_definitions().get(id),
        Some(DefinitionDescriptorV1::HostProfile(descriptor))
            if descriptor.abi_version == ABI_VERSION && descriptor.abi_hash == profile.abi()
                && descriptor.metering == profile.metering_id()
    )
}

/// Whether this root permits the interface profile or an explicitly selected named profile.
pub(crate) fn is_selected(world: &impl WorldReadOnly, profile: ResolvedIvmProfile) -> bool {
    // Only the descriptor instruction execution owner may construct a carrier invocation.
    // Selecting its definition never widens any installed raw, contract or trigger interface.
    if !IvmProfileId::IMPLEMENTED.contains(&profile.id())
        || profile.id() == IvmProfileId::C10_GENERIC_CARRIER
    {
        return false;
    }
    profile.is_implicit()
        || world
            .runtime_selection()
            .active
            .iter()
            .any(|id| activates(world, id, profile))
}

/// Resolve the bound profile of a prepared object, a warm cache entry or a VM for this root.
///
/// `None` means the root does not select the profile: the object must not be used, whatever
/// cache holds it.
pub(crate) fn resolve_selected(
    world: &impl WorldReadOnly,
    id: IvmProfileId,
) -> Option<ResolvedIvmProfile> {
    let profile = ResolvedIvmProfile::of_id(id);
    is_selected(world, profile).then_some(profile)
}

/// Resolve the profile of artifact bytes submitted through a first-release interface.
///
/// A named policy must be selected and match the fixed header's exact ABI hash. Short
/// or foreign headers reach the ordinary parser, which authenticates every header field
/// in order and rejects malformed or unselected artifacts.
pub(crate) fn resolve_artifact(world: &impl WorldReadOnly, bytes: &[u8]) -> ResolvedIvmProfile {
    IvmProfileId::declared(bytes)
        .and_then(|id| resolve_selected(world, id))
        .unwrap_or_else(ResolvedIvmProfile::interface_default)
}

/// Resolve the profile an authenticated ABI hash names: the hash of a manifest or of a
/// deployed binding.
///
/// `None` for a hash no implemented profile carries and for a profile this root does not
/// select. There is no fallback profile.
pub(crate) fn resolve_abi_hash(
    world: &impl WorldReadOnly,
    hash: &[u8; 32],
) -> Option<ResolvedIvmProfile> {
    IvmProfileId::of_abi_hash(hash).and_then(|id| resolve_selected(world, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMED: SyscallPolicy = SyscallPolicy::AbiV1RuntimeLifecycle;

    fn selected_world() -> crate::state::World {
        let world = crate::state::World::new();
        for module in [
            crate::runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
            crate::runtime::catalog::additions::CONTRACT_LIFECYCLE.module,
        ] {
            crate::runtime::activate_additions_for_testing(&world, module)
                .expect("activate the lifecycle additions");
        }
        world
    }

    fn header(policy: SyscallPolicy) -> Vec<u8> {
        ivm::ProgramMetadata::default().encode_for_profile(IvmProfileId::of_policy(policy))
    }

    #[test]
    fn oracle_candidate_is_distinct_and_unavailable_for_execution() {
        let world = selected_world();
        let view = world.view();
        let profile = ResolvedIvmProfile::of_policy(SyscallPolicy::AbiV1Oracle);
        assert!(!profile.is_implicit());
        assert_ne!(profile.definition_id(), DefinitionId([0; 32]));
        assert_ne!(
            profile.metering_id(),
            ResolvedIvmProfile::interface_default().metering_id()
        );
        assert!(resolve_abi_hash(&view, &profile.abi()).is_none());
        assert!(resolve_selected(&view, profile.id()).is_none());
    }

    #[test]
    fn interfaces_resolve_one_abi_v1_profile() {
        let interface = ResolvedIvmProfile::interface_default();
        assert_eq!(interface.id().policy(), SyscallPolicy::AbiV1);
        assert_eq!(interface.id(), IvmProfileId::C10_ABI_V1);
        assert_eq!(
            interface.abi(),
            ivm::syscalls::compute_abi_hash(SyscallPolicy::AbiV1)
        );
        assert!(interface.is_implicit());
        for id in IvmProfileId::IMPLEMENTED {
            let profile = ResolvedIvmProfile::of_id(id);
            assert_eq!(profile.id(), id);
            let ordinary = <[u8; 32]>::from(ivm::gas::schedule_hash());
            if id == IvmProfileId::C10_AXT_PAIR {
                assert_ne!(profile.metering_id(), ordinary);
                assert_eq!(
                    profile.metering_id(),
                    <[u8; 32]>::from(ivm::gas::schedule_hash_for_policy(id.policy()).unwrap())
                );
            } else {
                assert_eq!(profile.metering_id(), ordinary);
            }
            assert_eq!(profile.is_implicit(), id == IvmProfileId::C10_ABI_V1);
        }
        assert_ne!(
            ResolvedIvmProfile::of_policy(NAMED).definition_id(),
            interface.definition_id()
        );
    }

    #[test]
    fn resolved_definitions_are_the_host_profiles_the_release_publishes() {
        let catalog = crate::runtime::catalog::release_catalog().expect("release catalog");
        let published = crate::runtime::attestation::release_host_profiles(catalog);
        for id in IvmProfileId::IMPLEMENTED {
            let profile = ResolvedIvmProfile::of_id(id);
            if id == IvmProfileId::C10_GENERIC_CARRIER {
                assert!(
                    !published.contains(&profile.definition_id()),
                    "unfinished carrier vertical is not advertised"
                );
                continue;
            }
            assert!(
                published.contains(&profile.definition_id()),
                "the release publishes the definition of {id:?}"
            );
            assert_eq!(
                catalog.definitions.get(&profile.definition_id()),
                Some(&DefinitionDescriptorV1::HostProfile(
                    HostProfileDescriptorV1 {
                        abi_version: 1,
                        abi_hash: profile.abi(),
                        metering: profile.metering_id(),
                    }
                ))
            );
        }
        // The initial selection activates exactly the interface profile's definition.
        let initial = crate::state::World::new();
        let view = initial.view();
        let interface = ResolvedIvmProfile::interface_default();
        assert_eq!(
            crate::runtime::attestation::committed_host_profiles(&view),
            vec![interface.definition_id()]
        );
        assert!(activates(&view, &interface.definition_id(), interface));
        let named = ResolvedIvmProfile::of_policy(NAMED);
        assert!(!activates(&view, &interface.definition_id(), named));
        let selected = selected_world();
        let view = selected.view();
        assert!(
            view.runtime_selection()
                .active
                .contains(&named.definition_id())
        );
        assert!(activates(&view, &named.definition_id(), named));
        assert!(!activates(&view, &named.definition_id(), interface));
    }

    #[test]
    fn c10_service_selection_preserves_the_ordinary_host_and_artifact_profile() {
        use crate::runtime::{attestation, catalog};
        use crate::smartcontracts::ivm::host_profile::ensure_at_height;

        let initial = crate::state::World::new();
        let enabled = crate::state::World::new();
        crate::runtime::activate_additions_for_testing(
            &enabled,
            catalog::additions::IVM_C10.module,
        )
        .expect("activate the full C10 addition");
        let interface = ResolvedIvmProfile::interface_default();
        let bytes = header(SyscallPolicy::AbiV1);
        for (world, selected) in [(&initial, false), (&enabled, true)] {
            let view = world.view();
            assert_eq!(
                catalog::ivm_c10::selected(view.runtime_selection()),
                selected
            );
            assert_eq!(
                attestation::committed_host_profiles(&view),
                vec![interface.definition_id()]
            );
            assert!(activates(&view, &interface.definition_id(), interface));
            assert_eq!(resolve_selected(&view, interface.id()), Some(interface));
            assert_eq!(resolve_abi_hash(&view, &interface.abi()), Some(interface));
            assert_eq!(resolve_artifact(&view, &bytes), interface);
            assert!(ensure_at_height(&view, interface.id(), 1).is_ok());
        }
    }

    #[test]
    fn artifact_resolution_follows_the_interface_the_advertised_hash_and_the_selection() {
        let initial = crate::state::World::new();
        let selected = selected_world();
        let interface = ResolvedIvmProfile::interface_default();
        let named = ResolvedIvmProfile::of_policy(NAMED);
        let initial_header = header(SyscallPolicy::AbiV1);
        let named_header = header(NAMED);
        let mut unknown = header(SyscallPolicy::AbiV1);
        unknown[ivm_abi::metadata::HEADER_ABI_HASH_OFFSET] ^= 1;
        let mut code_after_header = header(NAMED);
        code_after_header.extend_from_slice(&[0xFF; 9]);
        let cases: [(&[u8], ResolvedIvmProfile, ResolvedIvmProfile); 7] = [
            (initial_header.as_slice(), interface, interface),
            // An unselected named profile resolves to the interface profile, whose own header
            // check then refuses the artifact.
            (named_header.as_slice(), interface, named),
            (code_after_header.as_slice(), interface, named),
            (unknown.as_slice(), interface, interface),
            (&named_header[..47], interface, interface),
            (b"short".as_slice(), interface, interface),
            (&[], interface, interface),
        ];
        for (bytes, in_initial, in_selected) in cases {
            assert_eq!(resolve_artifact(&initial.view(), bytes), in_initial);
            assert_eq!(resolve_artifact(&selected.view(), bytes), in_selected);
            for world in [&initial, &selected] {
                assert_eq!(
                    super::super::artifact_profile(&world.view(), bytes),
                    resolve_artifact(&world.view(), bytes).id(),
                    "the artifact accessor uses the same profile"
                );
            }
        }
    }

    #[test]
    fn hash_and_prepared_resolution_require_the_roots_selection() {
        let initial = crate::state::World::new();
        let selected = selected_world();
        let interface = ResolvedIvmProfile::interface_default();
        let named = ResolvedIvmProfile::of_policy(NAMED);
        for (world, named_selected) in [(&initial, false), (&selected, true)] {
            let view = world.view();
            assert_eq!(resolve_abi_hash(&view, &interface.abi()), Some(interface));
            assert_eq!(
                resolve_abi_hash(&view, &named.abi()),
                named_selected.then_some(named)
            );
            assert_eq!(resolve_abi_hash(&view, &[0; 32]), None);
            assert_eq!(resolve_selected(&view, interface.id()), Some(interface));
            assert_eq!(
                resolve_selected(&view, named.id()),
                named_selected.then_some(named)
            );
            assert!(is_selected(&view, interface));
            assert_eq!(is_selected(&view, named), named_selected);
            for profile in [interface, named] {
                assert_eq!(
                    super::super::known_selected_abi(&view, &profile.abi()),
                    resolve_abi_hash(&view, &profile.abi()).is_some()
                );
            }
            assert!(!super::super::known_selected_abi(&view, &[0; 32]));
        }
        // An empty selection still resolves only the ordinary interface.
        let mut block = initial.block();
        block.runtime_selection.get_mut().active.clear();
        assert!(is_selected(&block, interface));
        assert!(!is_selected(&block, named));
        assert_eq!(resolve_artifact(&block, &header(NAMED)), interface);
        assert_eq!(
            resolve_abi_hash(&selected.view(), &interface.abi()),
            Some(interface)
        );
    }
}

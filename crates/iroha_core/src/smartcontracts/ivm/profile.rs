//! Resolution of the IVM execution profile of an artifact, contract or invocation.
//!
//! A profile decides the header layout, instruction set, admission order, fault semantics and
//! metering of an execution. It is resolved here, from authenticated context, before any header
//! byte is parsed (`specs/runtime/taira_dual_host_profile.md`):
//!
//! 1. The interface. Every first-release registration and execution interface names C10's ABI V1
//!    profile, the one this release founds roots with
//!    ([`ResolvedIvmProfile::interface_default`]).
//! 2. Another profile. An artifact advertises it by the ABI hash in its fixed header, read at the
//!    layout of that profile's own engine, and it resolves only when the root's selection
//!    activates it ([`resolve_artifact`]).
//! 3. An authenticated ABI hash of a manifest or deployed binding ([`resolve_abi_hash`]).
//! 4. A prepared object or warm cache entry: its bound profile, accepted only when the root
//!    selects it ([`resolve_selected`]).
//!
//! The frozen baseline engine is selected by one state alone, the governed restoration
//! ([`crate::runtime::retired_host_profile::restored`]): Taira's original definition beside this
//! release's own. In every other state its artifacts resolve to the interface profile, whose
//! parser refuses them exactly as before this resolver existed.
//!
//! Resolution never authorizes an invocation. The effective restrictions of the selected
//! definition are rechecked at every invocation (`host_profile`), and cache residency grants
//! nothing. No path decodes an artifact under one engine and then retries under another.

use iroha_data_model::runtime::definition::{DefinitionDescriptorV1, DefinitionId};
use ivm::{IvmEngine, IvmProfileId, SyscallPolicy};
use mv::storage::StorageReadOnly as _;

use crate::{runtime::retired_host_profile, state::WorldReadOnly};

/// ABI version every implemented profile declares.
const ABI_VERSION: u16 = 1;

/// One execution profile resolved for a root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedIvmProfile {
    id: IvmProfileId,
}

impl ResolvedIvmProfile {
    /// The compiled profile of a named host policy.
    ///
    /// This names an implemented profile; it does not establish that any root selects it.
    #[cfg(test)]
    pub(crate) const fn of_policy(policy: SyscallPolicy) -> Self {
        Self::of_id(IvmProfileId::of_policy(policy))
    }

    /// The compiled profile of a cache or VM identity.
    pub(crate) const fn of_id(id: IvmProfileId) -> Self {
        Self { id }
    }

    /// The profile every first-release registration and execution interface names: contract code
    /// registration, raw IVM execution, trigger registration and the executor upgrade.
    pub(crate) const fn interface_default() -> Self {
        Self::of_id(IvmProfileId::of_policy(SyscallPolicy::AbiV1))
    }

    /// Compiled identity bound into cache keys.
    pub(crate) const fn id(&self) -> IvmProfileId {
        self.id
    }

    /// Engine that admits and executes the profile.
    pub(crate) const fn engine(&self) -> IvmEngine {
        self.id.engine()
    }

    /// ABI descriptor of the profile, as artifacts and manifests carry it.
    pub(crate) fn abi(&self) -> [u8; 32] {
        self.id.abi_hash()
    }

    /// Whether a root may use the profile without selecting a definition for it.
    ///
    /// The interface profile keeps its original admission rule: it is not looked up in the
    /// selection. The baseline and the runtime-lifecycle profile are never implicit.
    pub(crate) fn is_implicit(&self) -> bool {
        *self == Self::interface_default()
    }
}

/// The profile a path with no root in scope applies to artifact bytes: the interface profile.
/// A path with a root resolves with [`resolve_artifact`].
pub(crate) const fn interface_profile_id() -> IvmProfileId {
    ResolvedIvmProfile::interface_default().id()
}

/// Whether the published definition `id` is a host profile that activates `profile`.
///
/// The match is on ABI version and ABI hash, as before this resolver existed. The baseline engine
/// implements one exact definition, metering schedule included, so only that identity activates
/// it.
pub(crate) fn activates(
    world: &impl WorldReadOnly,
    id: &DefinitionId,
    profile: ResolvedIvmProfile,
) -> bool {
    (profile.engine() != IvmEngine::Baseline || *id == retired_host_profile::ID)
        && matches!(
            world.runtime_definitions().get(id),
            Some(DefinitionDescriptorV1::HostProfile(descriptor))
                if descriptor.abi_version == ABI_VERSION && descriptor.abi_hash == profile.abi()
        )
}

/// Whether this root may resolve `profile`.
///
/// Under Taira's original host profile alone nothing is selected. Otherwise the interface profile
/// is; the baseline is exactly while the root's selection is the governed restoration; and any
/// other profile is when an active definition of the selection activates it.
pub(crate) fn is_selected(world: &impl WorldReadOnly, profile: ResolvedIvmProfile) -> bool {
    if super::retired_host_profile_selected(world) {
        return false;
    }
    if profile.is_implicit() {
        return true;
    }
    if profile.engine() == IvmEngine::Baseline && !super::baseline_host_profile_restored(world) {
        return false;
    }
    world
        .runtime_selection()
        .active
        .iter()
        .any(|id| activates(world, id, profile))
}

/// Resolve the bound profile of a prepared object, a warm cache entry or a VM for this root.
///
/// `None` means the root does not select the profile.
pub(crate) fn resolve_selected(
    world: &impl WorldReadOnly,
    id: IvmProfileId,
) -> Option<ResolvedIvmProfile> {
    let profile = ResolvedIvmProfile::of_id(id);
    is_selected(world, profile).then_some(profile)
}

/// Resolve the profile of artifact bytes.
///
/// Another profile than the interface's is resolved only when the artifact advertises its exact
/// ABI hash, read at the fixed-header position of that profile's own engine, and the root selects
/// it. Everything else, including a short or unknown header, resolves to the interface profile,
/// whose parser then authenticates every header field in its own order and refuses a foreign
/// hash. This compares one hash per selected profile at a fixed position; it parses no header and
/// never retries a decoder. No byte string advertises two profiles
/// (`ivm_abi::profile`, `no_program_declares_both_layouts`), so the order of the search decides
/// nothing.
pub(crate) fn resolve_artifact(world: &impl WorldReadOnly, bytes: &[u8]) -> ResolvedIvmProfile {
    let interface = ResolvedIvmProfile::interface_default();
    IvmProfileId::IMPLEMENTED
        .into_iter()
        .filter(|id| *id != interface.id())
        .map(ResolvedIvmProfile::of_id)
        .find(|named| {
            named.engine().header_layout().advertised_abi_hash(bytes) == Some(&named.abi())
                && is_selected(world, *named)
        })
        .unwrap_or(interface)
}

/// Resolve the profile an authenticated ABI hash names: the hash of a manifest or of a deployed
/// binding.
///
/// `None` for a hash no implemented profile carries and for a profile this root does not select.
/// There is no fallback profile.
pub(crate) fn resolve_abi_hash(
    world: &impl WorldReadOnly,
    hash: &[u8; 32],
) -> Option<ResolvedIvmProfile> {
    IvmProfileId::IMPLEMENTED
        .into_iter()
        .find(|id| id.abi_hash() == *hash)
        .and_then(|id| resolve_selected(world, id))
}

#[cfg(test)]
pub(in crate::smartcontracts::ivm) mod tests;
